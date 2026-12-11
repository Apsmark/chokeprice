// SPDX-License-Identifier: MPL-2.0
//! Data-driven Main Menu (`Home`, `NewGame`, `About`, and navigable sub-screen views).

use std::collections::BTreeMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::app::AppExit;
use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;
use net_protocol::{blake3_hex, sanitize_peer_name};
use server_headless::check_udp_port_bindable;
use sim_core::{PlanetProfile, PlayerId, compute_mod_set_hash};

use crate::cli::{generate_client_id, resolve_join_server_addr};
use crate::hud::format_milli;
use crate::mods::{
    DevModsDir, ModRegistry, ModValidationStatus, ModsRootDir, resolve_mod_roots,
    resolve_mods_enabled_file,
};
use crate::net::{
    ConnectionFailureNotice, NetShutdownQueries, SessionMode, abort_connecting_to_multiplayer,
    shutdown_active_network_session,
};
use crate::paths::UserDirs;
use crate::save_io::{SaveCatalog, load_slot, resolve_active_saves_dir, scan_saves_dir};
use crate::settings::UserSettings;
use crate::sim::HudToast;
use crate::state::{ActiveSessionConfig, AppState, MenuScreen, PlayState};
use crate::ui::connecting::cancel_reason;
use crate::ui::pause_menu::PauseSubPanel;
use crate::ui::save_browser::refresh_catalog_from_env;
use crate::ui::widgets::{
    ButtonSelected, FocusedField, InputFilter, TextField, TextFieldValueText, UiEscIntercepted,
    menu_button_bundle, panel_frame_bundle, screen_backdrop_bundle, text_field_bundle,
};
use crate::ui::{
    AssetsRootDir, HostWorldMode, LobbyMenuAction, LobbyTab, MenuAction, MenuLayout,
    ModsMenuAction, SavesRootDir, UiKeyboardSet, UiSyncSet, UiSystemSet, UiTheme,
    UnavailableBehavior, menu_toast_banner_bundle,
};

const SEED_FIELD_ID: &str = "new_game_seed";
const LOBBY_NAME_FIELD_ID: &str = "lobby_player_name";
const LOBBY_HOST_PORT_FIELD_ID: &str = "lobby_host_port";
const LOBBY_HOST_SEED_FIELD_ID: &str = "lobby_host_seed";
const LOBBY_JOIN_ADDR_FIELD_ID: &str = "lobby_join_addr";

/// Root marker for the Main Menu Home view.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MainMenuRoot;

/// Root marker for the New Game planet selector view.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct NewGameMenuRoot;

/// Root marker for the About screen view.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct AboutMenuRoot;

/// Root marker for the Mod Manager screen (`MenuScreen::Mods`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ModsMenuRoot;

/// Scrollable list container holding discovered mod cards inside [`ModsMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ModsListContainer;

/// Active and draft `mod_set_hash` prefix text inside [`ModsMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ModsHashText;

/// Inline validation/apply feedback text inside [`ModsMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ModsStatusText;

/// Uncommitted mod row displayed inside the Mod Manager UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModsDraftEntry {
    pub id: String,
    pub folder_name: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub source_label: &'static str,
    pub status: ModValidationStatus,
    pub content_hash: [u8; 32],
    pub enabled: bool,
}

/// Uncommitted Mod Manager selection & load order edited until **Apply** or **Back**.
#[derive(Resource, Default, Clone, Debug)]
pub struct ModsDraft {
    pub entries: Vec<ModsDraftEntry>,
    pub status_message: Option<(String, bool)>,
    pub dirty_list: bool,
    pub rebuild_panel: bool,
}

impl ModsDraft {
    #[must_use]
    pub fn from_registry(registry: &ModRegistry) -> Self {
        let entries = registry
            .discovered()
            .iter()
            .map(|entry| {
                let id = entry.display_id().to_owned();
                let (author, description) = match &entry.manifest {
                    Some(m) => (m.author.clone(), m.description.clone()),
                    None => (String::new(), String::new()),
                };
                let enabled = entry.is_valid()
                    && entry.id().is_some_and(|mod_id| registry.is_enabled(mod_id));
                ModsDraftEntry {
                    id,
                    folder_name: entry.folder_name.clone(),
                    name: entry.display_name().to_owned(),
                    version: entry.version().to_owned(),
                    author,
                    description,
                    source_label: entry.source_label,
                    status: entry.status.clone(),
                    content_hash: entry.content_hash,
                    enabled,
                }
            })
            .collect();
        Self {
            entries,
            status_message: None,
            dirty_list: false,
            rebuild_panel: false,
        }
    }

    #[must_use]
    pub fn candidate_enabled_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.enabled && e.status.is_valid())
            .map(|e| e.id.clone())
            .collect()
    }

    #[must_use]
    pub fn preview_mod_set_hash(&self) -> [u8; 32] {
        let stamps: Vec<sim_core::ModStamp> = self
            .entries
            .iter()
            .filter(|e| e.enabled && e.status.is_valid())
            .map(|e| sim_core::ModStamp {
                id: e.id.clone(),
                version: e.version.clone(),
                content_hash: e.content_hash,
            })
            .collect();
        compute_mod_set_hash(&stamps)
    }
}

/// Selectable planet list button carrying its index in [`NewGameState::planets`].
#[derive(Component, Reflect, Debug, Clone, Copy)]
#[reflect(Component)]
pub struct PlanetListOption(pub usize);

/// Marker for the New Game planetary telemetry text node.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PlanetStatsText;

/// Marker for inline New Game seed validation error text.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct SeedValidationText;

/// Discovered planet entry for the New Game selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanetEntry {
    pub profile: PlanetProfile,
    pub source_label: String,
}

/// Active state for the New Game planet & seed configurator.
#[derive(Resource, Default, Debug)]
pub struct NewGameState {
    pub planets: Vec<PlanetEntry>,
    pub selected_idx: usize,
    pub seed_error: Option<String>,
    pub rng_counter: u64,
}

impl NewGameState {
    pub fn selected_planet(&self) -> Option<&PlanetEntry> {
        self.planets.get(self.selected_idx)
    }
}

#[derive(SystemParam)]
pub(crate) struct MenuDispatchCtx<'w, 's> {
    app_state: Res<'w, State<AppState>>,
    next_app_state: ResMut<'w, NextState<AppState>>,
    next_menu_screen: Option<ResMut<'w, NextState<MenuScreen>>>,
    next_play_state: Option<ResMut<'w, NextState<PlayState>>>,
    session_config: ResMut<'w, ActiveSessionConfig>,
    mods: Option<Res<'w, ModRegistry>>,
    new_game: ResMut<'w, NewGameState>,
    pause_sub_panel: ResMut<'w, PauseSubPanel>,
    focused: ResMut<'w, FocusedField>,
    toast: ResMut<'w, HudToast>,
    fields: Query<'w, 's, &'static mut TextField>,
    app_exit: MessageWriter<'w, AppExit>,
}

/// Root marker for the Multiplayer Co-op Lobby screen.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MultiplayerMenuRoot;

/// Tab selector button (`Host` / `Join`) inside [`MultiplayerMenuRoot`].
#[derive(Component, Reflect, Debug, Clone, Copy)]
#[reflect(Component)]
pub struct LobbyTabButton(pub LobbyTab);

/// Container for the Host tab body inside [`MultiplayerMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct LobbyHostSection;

/// Container for the Join tab body inside [`MultiplayerMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct LobbyJoinSection;

/// Host world-source selector button (`NewPlanet` / `SavedSlot`).
#[derive(Component, Reflect, Debug, Clone, Copy)]
#[reflect(Component)]
pub struct HostModeButton(pub HostWorldMode);

/// Container for Host -> New Planet controls.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct HostNewPlanetSection;

/// Container for Host -> Saved Colony selector.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct HostSavedSlotSection;

/// Selectable planet button inside the Multiplayer Host tab.
#[derive(Component, Reflect, Debug, Clone, Copy)]
#[reflect(Component)]
pub struct HostPlanetOption(pub usize);

/// Selectable save-slot button inside the Multiplayer Host tab.
#[derive(Component, Reflect, Debug, Clone, Copy)]
#[reflect(Component)]
pub struct HostSaveOption(pub usize);

/// Marker for planetary telemetry text in the Multiplayer Host tab.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct HostPlanetStatsText;

/// Inline validation / connection-failure banner container inside [`MultiplayerMenuRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct LobbyErrorBanner;

/// Text node inside [`LobbyErrorBanner`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct LobbyErrorBannerText;

/// Draft state for the Multiplayer Host/Join co-op lobby pre-populated from `UserSettings::multiplayer`.
#[derive(Resource, Default, Debug, Clone)]
pub struct LobbyDraft {
    pub active_tab: LobbyTab,
    pub host_world_mode: HostWorldMode,
    pub player_name: String,
    pub host_port: String,
    pub host_seed: String,
    pub join_addr: String,
    pub planets: Vec<PlanetEntry>,
    pub selected_planet_idx: usize,
    pub selected_save_idx: usize,
    pub rng_counter: u64,
    pub status_error: Option<String>,
}

impl LobbyDraft {
    #[must_use]
    pub fn selected_planet(&self) -> Option<&PlanetEntry> {
        self.planets.get(self.selected_planet_idx)
    }
}

#[derive(SystemParam)]
pub(crate) struct LobbyDispatchCtx<'w, 's> {
    app_state: Res<'w, State<AppState>>,
    next_app_state: ResMut<'w, NextState<AppState>>,
    next_menu_screen: Option<ResMut<'w, NextState<MenuScreen>>>,
    session_config: ResMut<'w, ActiveSessionConfig>,
    lobby: ResMut<'w, LobbyDraft>,
    settings: ResMut<'w, UserSettings>,
    user_dirs: Option<Res<'w, UserDirs>>,
    saves_root: Option<Res<'w, SavesRootDir>>,
    mods: Option<Res<'w, ModRegistry>>,
    catalog: ResMut<'w, SaveCatalog>,
    notice: ResMut<'w, ConnectionFailureNotice>,
    focused: ResMut<'w, FocusedField>,
    toast: ResMut<'w, HudToast>,
    fields: Query<'w, 's, &'static mut TextField>,
}

#[derive(SystemParam)]
pub(crate) struct ModsDispatchCtx<'w> {
    assets_dir: Res<'w, AssetsRootDir>,
    theme: ResMut<'w, UiTheme>,
    session_config: ResMut<'w, ActiveSessionConfig>,
    mods: ResMut<'w, ModRegistry>,
    draft: ResMut<'w, ModsDraft>,
    user_dirs: Option<Res<'w, UserDirs>>,
    mods_root: Option<Res<'w, ModsRootDir>>,
    dev_mods: Option<Res<'w, DevModsDir>>,
    saves_root: Option<Res<'w, SavesRootDir>>,
    catalog: ResMut<'w, SaveCatalog>,
    focused: ResMut<'w, FocusedField>,
    toast: ResMut<'w, HudToast>,
}

/// Register Main Menu lifecycle systems, `Esc` navigation, and centralized action dispatch.
pub(crate) fn register_main_menu_plugin(app: &mut App) {
    app.register_type::<MainMenuRoot>()
        .register_type::<NewGameMenuRoot>()
        .register_type::<AboutMenuRoot>()
        .register_type::<ModsMenuRoot>()
        .register_type::<ModsListContainer>()
        .register_type::<ModsHashText>()
        .register_type::<ModsStatusText>()
        .register_type::<MultiplayerMenuRoot>()
        .register_type::<LobbyTabButton>()
        .register_type::<LobbyHostSection>()
        .register_type::<LobbyJoinSection>()
        .register_type::<HostModeButton>()
        .register_type::<HostNewPlanetSection>()
        .register_type::<HostSavedSlotSection>()
        .register_type::<HostPlanetOption>()
        .register_type::<HostSaveOption>()
        .register_type::<HostPlanetStatsText>()
        .register_type::<LobbyErrorBanner>()
        .register_type::<LobbyErrorBannerText>()
        .register_type::<PlanetListOption>()
        .register_type::<PlanetStatsText>()
        .register_type::<SeedValidationText>()
        .init_resource::<NewGameState>()
        .init_resource::<LobbyDraft>()
        .init_resource::<ModsDraft>()
        .add_systems(OnEnter(MenuScreen::Home), spawn_home_menu)
        .add_systems(OnEnter(MenuScreen::NewGame), spawn_new_game_menu)
        .add_systems(OnExit(MenuScreen::NewGame), clear_menu_focus)
        .add_systems(OnEnter(MenuScreen::Multiplayer), spawn_multiplayer_menu)
        .add_systems(OnExit(MenuScreen::Multiplayer), clear_menu_focus)
        .add_systems(OnEnter(MenuScreen::About), spawn_about_menu)
        .add_systems(OnEnter(MenuScreen::Mods), spawn_mods_menu)
        .add_systems(OnExit(AppState::MainMenu), clear_menu_focus)
        .add_systems(
            Update,
            handle_main_menu_escape
                .in_set(UiKeyboardSet::EscapeHandlers)
                .run_if(in_state(AppState::MainMenu)),
        )
        .add_systems(
            Update,
            (
                dispatch_menu_actions,
                dispatch_lobby_actions,
                dispatch_mods_actions,
            )
                .in_set(UiSystemSet::DispatchActions)
                .run_if(on_message::<MenuAction>),
        )
        .add_systems(
            Update,
            (
                sync_new_game_visuals.run_if(in_state(MenuScreen::NewGame)),
                sync_multiplayer_visuals.run_if(in_state(MenuScreen::Multiplayer)),
                sync_mods_visuals.run_if(in_state(MenuScreen::Mods)),
            )
                .in_set(UiSyncSet::DomainState),
        );
}

fn clear_menu_focus(mut focused: ResMut<FocusedField>) {
    focused.0 = None;
}

/// Return the newest valid `.cpsave` path and header inside `saves_dir`, if any.
#[cfg(test)]
pub fn find_latest_valid_save(saves_dir: &Path) -> Option<(PathBuf, sim_core::SaveHeader)> {
    crate::save_io::scan_saves_dir(saves_dir, &[])
        .entries
        .into_iter()
        .next()
        .map(|entry| (entry.path, entry.header))
}

/// Discover valid planet profiles from `assets/planets/*.ron` plus optional mod planet directories.
pub fn discover_planets_with_mod_dirs(
    assets_dir: &Path,
    mod_planet_dirs: &[(&str, PathBuf)],
    fallback: &PlanetProfile,
) -> Vec<PlanetEntry> {
    let mut by_id: BTreeMap<String, PlanetEntry> = BTreeMap::new();
    scan_planet_dir(&assets_dir.join("planets"), "Core", &mut by_id);
    for (mod_id, dir) in mod_planet_dirs {
        scan_planet_dir(dir, mod_id, &mut by_id);
    }

    if by_id.is_empty() {
        by_id.insert(
            fallback.id.clone(),
            PlanetEntry {
                profile: fallback.clone(),
                source_label: "Built-in Fallback".to_owned(),
            },
        );
    }

    let mut planets: Vec<PlanetEntry> = by_id.into_values().collect();
    planets.sort_by(|a, b| {
        (a.profile.id != "mars_prototype")
            .cmp(&(b.profile.id != "mars_prototype"))
            .then_with(|| a.profile.name.cmp(&b.profile.name))
            .then_with(|| a.profile.id.cmp(&b.profile.id))
    });
    planets
}

fn scan_planet_dir(dir: &Path, source_label: &str, by_id: &mut BTreeMap<String, PlanetEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut ron_paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("ron"))
        .collect();
    ron_paths.sort();

    for path in ron_paths {
        match PlanetProfile::load_from_path(&path) {
            Ok(profile) => {
                by_id.insert(
                    profile.id.clone(),
                    PlanetEntry {
                        profile,
                        source_label: source_label.to_owned(),
                    },
                );
            }
            Err(err) => {
                warn!("Skipping invalid planet profile {}: {err}", path.display());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_home_menu(
    mut commands: Commands,
    theme: Res<UiTheme>,
    layout: Res<MenuLayout>,
    saves_root: Option<Res<SavesRootDir>>,
    user_dirs: Option<Res<UserDirs>>,
    mods: Option<Res<ModRegistry>>,
    mut catalog: ResMut<SaveCatalog>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut lobby: ResMut<LobbyDraft>,
    toast: Res<HudToast>,
) {
    notice.0 = None;
    lobby.status_error = None;
    refresh_catalog_from_env(
        saves_root.as_deref(),
        user_dirs.as_deref(),
        mods.as_deref(),
        &mut catalog,
    );
    let latest_save = catalog.newest().map(|e| (&e.path, &e.header));
    let saves_exist = catalog.has_saves();
    let footer_copy = match &latest_save {
        Some((_, hdr)) => format!(
            "Latest Save: {}  |  {} (Tick {})",
            hdr.save_name, hdr.planet_name, hdr.tick.0
        ),
        None if !catalog.invalid.is_empty() => format!(
            "Apsmark / Chokeprice | v{} | {} corrupt save(s) skipped",
            env!("CARGO_PKG_VERSION"),
            catalog.invalid.len()
        ),
        None => format!(
            "Apsmark / Chokeprice | v{} | Ready to deploy",
            env!("CARGO_PKG_VERSION")
        ),
    };

    commands
        .spawn((
            screen_backdrop_bundle("MainMenuRoot", &theme, false, None),
            MainMenuRoot,
            DespawnOnExit(MenuScreen::Home),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "MainMenuHomePanel",
                &theme,
                450.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("MainMenuTitle"),
                    Text::new(layout.title.clone()),
                    theme.text_font(theme.font_size_title_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("MainMenuSubtitle"),
                    Text::new(layout.subtitle.clone()),
                    theme.text_font(theme.font_size_subtitle_px),
                    TextColor(theme.text_secondary.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("MainMenuDivider"),
                    Node {
                        width: percent(100),
                        height: px(1.0),
                        margin: UiRect::vertical(px(6.0)),
                        ..default()
                    },
                    BackgroundColor(theme.panel_border.to_color()),
                    Pickable::IGNORE,
                ));

                panel.spawn(menu_toast_banner_bundle(&theme, &toast));

                for item in &layout.main_items {
                    let missing_saves = item.requires_saves && !saves_exist;
                    if missing_saves && item.when_unavailable == UnavailableBehavior::Hide {
                        continue;
                    }
                    let disabled = !item.enabled || missing_saves;
                    let badge_owned: Option<String> = if missing_saves {
                        item.badge.clone().or_else(|| Some("NO SAVES".to_owned()))
                    } else if item.requires_saves {
                        latest_save
                            .as_ref()
                            .map(|(_, h)| h.save_name.clone())
                            .or_else(|| item.badge.clone())
                    } else {
                        item.badge.clone()
                    };

                    panel.spawn(menu_button_bundle(
                        format!("MainMenuButton_{}", item.id),
                        item.label.clone(),
                        badge_owned.as_deref(),
                        item.action.clone(),
                        disabled,
                        false,
                        percent(100),
                        &theme,
                    ));
                }

                panel.spawn((
                    Name::new("MainMenuFooterText"),
                    Node {
                        margin: UiRect::top(px(8.0)),
                        ..default()
                    },
                    Text::new(footer_copy),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(theme.text_muted.to_color()),
                    Pickable::IGNORE,
                ));
            });
        });
}

fn spawn_new_game_menu(
    mut commands: Commands,
    theme: Res<UiTheme>,
    assets_dir: Res<AssetsRootDir>,
    session_config: Res<ActiveSessionConfig>,
    mods: Option<Res<ModRegistry>>,
    mut new_game: ResMut<NewGameState>,
) {
    let mod_planet_dirs = mods
        .as_deref()
        .map(ModRegistry::planet_dirs)
        .unwrap_or_default();
    new_game.planets = discover_planets_with_mod_dirs(
        &assets_dir.0,
        &mod_planet_dirs,
        &session_config.default_profile,
    );
    new_game.selected_idx = 0;
    new_game.seed_error = None;

    let selected = &new_game.planets[0];
    let initial_stats = format_planet_stats(selected);
    let initial_seed = selected.profile.seed.to_string();

    commands
        .spawn((
            screen_backdrop_bundle("NewGameMenuRoot", &theme, false, None),
            NewGameMenuRoot,
            DespawnOnExit(MenuScreen::NewGame),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle("NewGamePanel", &theme, 740.0, 14.0))
                .with_children(|panel| {
                    panel.spawn((
                        Name::new("NewGameTitle"),
                        Text::new("NEW EXPEDITION"),
                        theme.text_font(theme.font_size_heading_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn((
                        Name::new("NewGameSubtitle"),
                        Text::new("Select a planetary profile and deterministic map seed."),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.text_secondary.to_color()),
                        Pickable::IGNORE,
                    ));

                    // Two-column selector & telemetry container.
                    panel
                        .spawn(Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Row,
                            column_gap: px(18.0),
                            align_items: AlignItems::Stretch,
                            ..default()
                        })
                        .with_children(|columns| {
                            columns
                                .spawn((
                                    Name::new("PlanetListPanel"),
                                    Node {
                                        width: px(260.0),
                                        flex_direction: FlexDirection::Column,
                                        row_gap: px(8.0),
                                        ..default()
                                    },
                                ))
                                .with_children(|list| {
                                    list.spawn((
                                        Text::new("AVAILABLE PLANETS"),
                                        theme.text_font(theme.font_size_small_px),
                                        TextColor(theme.text_muted.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                    for (idx, entry) in new_game.planets.iter().enumerate() {
                                        let dims = format!(
                                            "{}x{}",
                                            entry.profile.width, entry.profile.height
                                        );
                                        list.spawn((
                                            PlanetListOption(idx),
                                            menu_button_bundle(
                                                format!("PlanetOption_{}", entry.profile.id),
                                                entry.profile.name.clone(),
                                                Some(dims.as_str()),
                                                MenuAction::SelectPlanet(idx),
                                                false,
                                                idx == 0,
                                                percent(100),
                                                &theme,
                                            ),
                                        ));
                                    }
                                });

                            columns
                                .spawn((
                                    Name::new("PlanetDetailsPanel"),
                                    Node {
                                        flex_grow: 1.0,
                                        padding: UiRect::all(px(16.0)),
                                        border: UiRect::all(px(theme.border_width_px)),
                                        border_radius: BorderRadius::all(CornerRadius::circular(
                                            px(theme.corner_radius_px),
                                        )),
                                        flex_direction: FlexDirection::Column,
                                        row_gap: px(12.0),
                                        ..default()
                                    },
                                    BackgroundColor(theme.card_bg.to_color()),
                                    BorderColor::all(theme.button_border.to_color()),
                                ))
                                .with_children(|details| {
                                    details.spawn((
                                        Text::new("PLANETARY TELEMETRY"),
                                        theme.text_font(theme.font_size_small_px),
                                        TextColor(theme.accent_amber.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                    details.spawn((
                                        Name::new("PlanetStatsText"),
                                        PlanetStatsText,
                                        Text::new(initial_stats),
                                        theme.text_font(theme.font_size_body_px),
                                        TextColor(theme.text_primary.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                    details
                                        .spawn(Node {
                                            width: percent(100),
                                            flex_direction: FlexDirection::Row,
                                            align_items: AlignItems::Center,
                                            column_gap: px(10.0),
                                            margin: UiRect::top(px(6.0)),
                                            ..default()
                                        })
                                        .with_children(|seed_row| {
                                            seed_row.spawn((
                                                Text::new("Seed:"),
                                                theme.text_font(theme.font_size_body_px),
                                                TextColor(theme.text_secondary.to_color()),
                                                Pickable::IGNORE,
                                            ));
                                            seed_row.spawn(text_field_bundle(
                                                "NewGameSeedField",
                                                TextField {
                                                    id: SEED_FIELD_ID,
                                                    value: initial_seed,
                                                    placeholder: "Numeric u64 seed".to_owned(),
                                                    max_len: 20,
                                                    filter: InputFilter::DigitsOnly,
                                                },
                                                215.0,
                                                &theme,
                                            ));
                                            seed_row.spawn(menu_button_bundle(
                                                "NewGameRandomizeSeedBtn".to_owned(),
                                                "Randomize",
                                                None,
                                                MenuAction::RandomizeSeed,
                                                false,
                                                false,
                                                px(120.0),
                                                &theme,
                                            ));
                                        });

                                    details.spawn((
                                        Name::new("SeedValidationText"),
                                        SeedValidationText,
                                        Visibility::Hidden,
                                        Text::new(""),
                                        theme.text_font(theme.font_size_small_px),
                                        TextColor(theme.accent_danger.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                });
                        });

                    // Footer action bar.
                    panel
                        .spawn(Node {
                            width: percent(100),
                            margin: UiRect::top(px(6.0)),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|footer| {
                            footer.spawn(menu_button_bundle(
                                "NewGameBackBtn".to_owned(),
                                "Back",
                                Some("ESC"),
                                MenuAction::OpenScreen(MenuScreen::Home),
                                false,
                                false,
                                px(160.0),
                                &theme,
                            ));
                            footer.spawn(menu_button_bundle(
                                "NewGameStartBtn".to_owned(),
                                "Start Game",
                                Some("SOLO"),
                                MenuAction::StartSoloGame,
                                false,
                                true,
                                px(200.0),
                                &theme,
                            ));
                        });
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn spawn_multiplayer_menu(
    mut commands: Commands,
    theme: Res<UiTheme>,
    assets_dir: Res<AssetsRootDir>,
    saves_root: Option<Res<SavesRootDir>>,
    user_dirs: Option<Res<UserDirs>>,
    mods: Option<Res<ModRegistry>>,
    session_config: Res<ActiveSessionConfig>,
    settings: Res<UserSettings>,
    mut catalog: ResMut<SaveCatalog>,
    mut lobby: ResMut<LobbyDraft>,
    mut notice: ResMut<ConnectionFailureNotice>,
    toast: Res<HudToast>,
) {
    refresh_catalog_from_env(
        saves_root.as_deref(),
        user_dirs.as_deref(),
        mods.as_deref(),
        &mut catalog,
    );
    let mod_planet_dirs = mods
        .as_deref()
        .map(ModRegistry::planet_dirs)
        .unwrap_or_default();
    lobby.planets = discover_planets_with_mod_dirs(
        &assets_dir.0,
        &mod_planet_dirs,
        &session_config.default_profile,
    );
    if lobby.selected_planet_idx >= lobby.planets.len() {
        lobby.selected_planet_idx = 0;
    }
    if lobby.selected_save_idx >= catalog.entries.len() {
        lobby.selected_save_idx = 0;
    }

    lobby.player_name = settings.multiplayer.player_name.clone();
    lobby.host_port = settings.multiplayer.default_port.to_string();
    lobby.join_addr = settings.multiplayer.last_join_addr.clone();
    lobby.host_seed = lobby
        .selected_planet()
        .map_or_else(|| "42".to_owned(), |entry| entry.profile.seed.to_string());

    if let Some(err_msg) = notice.0.take() {
        lobby.active_tab = LobbyTab::Join;
        lobby.status_error = Some(err_msg);
    } else {
        lobby.status_error = None;
    }

    let selected_planet = &lobby.planets[lobby.selected_planet_idx];
    let initial_stats = format_planet_stats(selected_planet);
    let active_mod_hash = mods
        .as_deref()
        .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
    let mod_hash_hex = blake3_hex(&active_mod_hash);
    let (err_display, err_vis, err_text) = match &lobby.status_error {
        Some(msg) => (Display::Flex, Visibility::Visible, format!("! {msg}")),
        None => (Display::None, Visibility::Hidden, String::new()),
    };

    commands
        .spawn((
            screen_backdrop_bundle("MultiplayerMenuRoot", &theme, false, None),
            MultiplayerMenuRoot,
            DespawnOnExit(MenuScreen::Multiplayer),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle("MultiplayerPanel", &theme, 780.0, 12.0))
                .with_children(|panel| {
                    panel.spawn((
                        Name::new("MultiplayerTitle"),
                        Text::new("CO-OP MULTIPLAYER LOBBY"),
                        theme.text_font(theme.font_size_heading_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn((
                        Name::new("MultiplayerSubtitle"),
                        Text::new(
                            "Host a shared-company Martian expedition or connect to a peer over UDP.",
                        ),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.text_secondary.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn(menu_toast_banner_bundle(&theme, &toast));
                    panel.spawn((
                        Name::new("LobbyErrorBanner"),
                        LobbyErrorBanner,
                        err_vis,
                        Node {
                            display: err_display,
                            width: percent(100),
                            padding: UiRect::axes(px(12.0), px(7.0)),
                            border: UiRect::all(px(theme.border_width_px)),
                            border_radius: BorderRadius::all(CornerRadius::circular(px(
                                theme.corner_radius_px,
                            ))),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.24, 0.06, 0.06, 0.92)),
                        BorderColor::all(theme.accent_danger.to_color()),
                        Pickable::IGNORE,
                        children![(
                            Name::new("LobbyErrorBannerText"),
                            LobbyErrorBannerText,
                            Text::new(err_text),
                            theme.text_font(theme.font_size_small_px),
                            TextColor(Color::srgb(1.0, 0.82, 0.78)),
                            Pickable::IGNORE,
                        )],
                    ));

                    // Shared callsign + Host/Join tab switcher.
                    panel
                        .spawn(Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            column_gap: px(12.0),
                            ..default()
                        })
                        .with_children(|top_row| {
                            top_row
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: px(8.0),
                                    ..default()
                                })
                                .with_children(|name_group| {
                                    name_group.spawn((
                                        Text::new("Callsign:"),
                                        theme.text_font(theme.font_size_body_px),
                                        TextColor(theme.text_secondary.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                    name_group.spawn(text_field_bundle(
                                        "LobbyPlayerNameField",
                                        TextField {
                                            id: LOBBY_NAME_FIELD_ID,
                                            value: lobby.player_name.clone(),
                                            placeholder: "Player".to_owned(),
                                            max_len: 16,
                                            filter: InputFilter::AnyPrintable,
                                        },
                                        210.0,
                                        &theme,
                                    ));
                                });
                            top_row
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    column_gap: px(8.0),
                                    ..default()
                                })
                                .with_children(|tabs| {
                                    tabs.spawn((
                                        LobbyTabButton(LobbyTab::Host),
                                        menu_button_bundle(
                                            "LobbyHostTabBtn".to_owned(),
                                            "Host Game",
                                            Some("SERVER"),
                                            MenuAction::Lobby(LobbyMenuAction::SelectTab(
                                                LobbyTab::Host,
                                            )),
                                            false,
                                            lobby.active_tab == LobbyTab::Host,
                                            px(185.0),
                                            &theme,
                                        ),
                                    ));
                                    tabs.spawn((
                                        LobbyTabButton(LobbyTab::Join),
                                        menu_button_bundle(
                                            "LobbyJoinTabBtn".to_owned(),
                                            "Join Game",
                                            Some("CLIENT"),
                                            MenuAction::Lobby(LobbyMenuAction::SelectTab(
                                                LobbyTab::Join,
                                            )),
                                            false,
                                            lobby.active_tab == LobbyTab::Join,
                                            px(185.0),
                                            &theme,
                                        ),
                                    ));
                                });
                        });

                    // HOST TAB BODY.
                    panel
                        .spawn((
                            Name::new("LobbyHostSection"),
                            LobbyHostSection,
                            Node {
                                display: if lobby.active_tab == LobbyTab::Host {
                                    Display::Flex
                                } else {
                                    Display::None
                                },
                                width: percent(100),
                                flex_direction: FlexDirection::Column,
                                row_gap: px(10.0),
                                ..default()
                            },
                        ))
                        .with_children(|host| {
                            host.spawn(Node {
                                width: percent(100),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                column_gap: px(12.0),
                                ..default()
                            })
                            .with_children(|cfg_row| {
                                cfg_row
                                    .spawn(Node {
                                        flex_direction: FlexDirection::Row,
                                        align_items: AlignItems::Center,
                                        column_gap: px(8.0),
                                        ..default()
                                    })
                                    .with_children(|port_group| {
                                        port_group.spawn((
                                            Text::new("UDP Port:"),
                                            theme.text_font(theme.font_size_body_px),
                                            TextColor(theme.text_secondary.to_color()),
                                            Pickable::IGNORE,
                                        ));
                                        port_group.spawn(text_field_bundle(
                                            "LobbyHostPortField",
                                            TextField {
                                                id: LOBBY_HOST_PORT_FIELD_ID,
                                                value: lobby.host_port.clone(),
                                                placeholder: "5000".to_owned(),
                                                max_len: 5,
                                                filter: InputFilter::DigitsOnly,
                                            },
                                            110.0,
                                            &theme,
                                        ));
                                    });
                                cfg_row
                                    .spawn(Node {
                                        flex_direction: FlexDirection::Row,
                                        column_gap: px(8.0),
                                        ..default()
                                    })
                                    .with_children(|mode_btns| {
                                        mode_btns.spawn((
                                            HostModeButton(HostWorldMode::NewPlanet),
                                            menu_button_bundle(
                                                "HostModeNewPlanetBtn".to_owned(),
                                                "New Planet",
                                                None,
                                                MenuAction::Lobby(
                                                    LobbyMenuAction::SelectHostWorldMode(
                                                        HostWorldMode::NewPlanet,
                                                    ),
                                                ),
                                                false,
                                                lobby.host_world_mode
                                                    == HostWorldMode::NewPlanet,
                                                px(165.0),
                                                &theme,
                                            ),
                                        ));
                                        mode_btns.spawn((
                                            HostModeButton(HostWorldMode::SavedSlot),
                                            menu_button_bundle(
                                                "HostModeSavedSlotBtn".to_owned(),
                                                "Saved Colony",
                                                Some(".cpsave"),
                                                MenuAction::Lobby(
                                                    LobbyMenuAction::SelectHostWorldMode(
                                                        HostWorldMode::SavedSlot,
                                                    ),
                                                ),
                                                false,
                                                lobby.host_world_mode
                                                    == HostWorldMode::SavedSlot,
                                                px(210.0),
                                                &theme,
                                            ),
                                        ));
                                    });
                            });

                            // Host -> New Planet sub-view.
                            host.spawn((
                                Name::new("HostNewPlanetSection"),
                                HostNewPlanetSection,
                                Node {
                                    display: if lobby.host_world_mode == HostWorldMode::NewPlanet {
                                        Display::Flex
                                    } else {
                                        Display::None
                                    },
                                    width: percent(100),
                                    flex_direction: FlexDirection::Row,
                                    column_gap: px(16.0),
                                    align_items: AlignItems::Stretch,
                                    ..default()
                                },
                            ))
                            .with_children(|columns| {
                                columns
                                    .spawn(Node {
                                        width: px(250.0),
                                        flex_direction: FlexDirection::Column,
                                        row_gap: px(6.0),
                                        ..default()
                                    })
                                    .with_children(|list| {
                                        for (idx, entry) in lobby.planets.iter().enumerate() {
                                            let dims = format!(
                                                "{}x{}",
                                                entry.profile.width, entry.profile.height
                                            );
                                            list.spawn((
                                                HostPlanetOption(idx),
                                                menu_button_bundle(
                                                    format!("HostPlanet_{}", entry.profile.id),
                                                    entry.profile.name.clone(),
                                                    Some(dims.as_str()),
                                                    MenuAction::Lobby(
                                                        LobbyMenuAction::SelectHostPlanet(idx),
                                                    ),
                                                    false,
                                                    idx == lobby.selected_planet_idx,
                                                    percent(100),
                                                    &theme,
                                                ),
                                            ));
                                        }
                                    });
                                columns
                                    .spawn((
                                        Node {
                                            flex_grow: 1.0,
                                            padding: UiRect::all(px(14.0)),
                                            border: UiRect::all(px(theme.border_width_px)),
                                            border_radius: BorderRadius::all(
                                                CornerRadius::circular(px(theme.corner_radius_px)),
                                            ),
                                            flex_direction: FlexDirection::Column,
                                            row_gap: px(10.0),
                                            ..default()
                                        },
                                        BackgroundColor(theme.card_bg.to_color()),
                                        BorderColor::all(theme.button_border.to_color()),
                                    ))
                                    .with_children(|details| {
                                        details.spawn((
                                            Name::new("HostPlanetStatsText"),
                                            HostPlanetStatsText,
                                            Text::new(initial_stats),
                                            theme.text_font(theme.font_size_small_px),
                                            TextColor(theme.text_primary.to_color()),
                                            Pickable::IGNORE,
                                        ));
                                        details
                                            .spawn(Node {
                                                width: percent(100),
                                                flex_direction: FlexDirection::Row,
                                                align_items: AlignItems::Center,
                                                column_gap: px(8.0),
                                                ..default()
                                            })
                                            .with_children(|seed_row| {
                                                seed_row.spawn((
                                                    Text::new("Seed:"),
                                                    theme.text_font(theme.font_size_small_px),
                                                    TextColor(theme.text_secondary.to_color()),
                                                    Pickable::IGNORE,
                                                ));
                                                seed_row.spawn(text_field_bundle(
                                                    "LobbyHostSeedField",
                                                    TextField {
                                                        id: LOBBY_HOST_SEED_FIELD_ID,
                                                        value: lobby.host_seed.clone(),
                                                        placeholder: "u64 seed".to_owned(),
                                                        max_len: 20,
                                                        filter: InputFilter::DigitsOnly,
                                                    },
                                                    210.0,
                                                    &theme,
                                                ));
                                                seed_row.spawn(menu_button_bundle(
                                                    "LobbyHostRandomSeedBtn".to_owned(),
                                                    "Randomize",
                                                    None,
                                                    MenuAction::Lobby(
                                                        LobbyMenuAction::RandomizeHostSeed,
                                                    ),
                                                    false,
                                                    false,
                                                    px(120.0),
                                                    &theme,
                                                ));
                                            });
                                    });
                            });

                            // Host -> Saved Colony sub-view.
                            host.spawn((
                                Name::new("HostSavedSlotSection"),
                                HostSavedSlotSection,
                                Node {
                                    display: if lobby.host_world_mode == HostWorldMode::SavedSlot {
                                        Display::Flex
                                    } else {
                                        Display::None
                                    },
                                    width: percent(100),
                                    max_height: px(220.0),
                                    flex_direction: FlexDirection::Column,
                                    row_gap: px(6.0),
                                    overflow: Overflow::scroll_y(),
                                    ..default()
                                },
                            ))
                            .with_children(|saves| {
                                if catalog.entries.is_empty() {
                                    saves.spawn((
                                        Text::new(
                                            "No valid .cpsave files found. Save a Solo/Host colony first or choose New Planet.",
                                        ),
                                        theme.text_font(theme.font_size_small_px),
                                        TextColor(theme.text_muted.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                } else {
                                    for (idx, entry) in catalog.entries.iter().enumerate() {
                                        let label = format!(
                                            "{} ({})  |  {}  |  Tick {}  |  {} cr",
                                            entry.header.save_name,
                                            entry.slot,
                                            entry.header.planet_name,
                                            entry.header.tick.0,
                                            format_milli(entry.header.credits_milli, false),
                                        );
                                        let badge = if entry.mod_compatible {
                                            None
                                        } else {
                                            Some("MOD MISMATCH")
                                        };
                                        saves.spawn((
                                            HostSaveOption(idx),
                                            menu_button_bundle(
                                                format!("HostSaveSlot_{}", entry.slot),
                                                label,
                                                badge,
                                                MenuAction::Lobby(
                                                    LobbyMenuAction::SelectHostSave(idx),
                                                ),
                                                false,
                                                idx == lobby.selected_save_idx,
                                                percent(100),
                                                &theme,
                                            ),
                                        ));
                                    }
                                }
                            });

                            host.spawn(Node {
                                width: percent(100),
                                margin: UiRect::top(px(4.0)),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|footer| {
                                footer.spawn(menu_button_bundle(
                                    "LobbyHostBackBtn".to_owned(),
                                    "Back",
                                    Some("ESC"),
                                    MenuAction::OpenScreen(MenuScreen::Home),
                                    false,
                                    false,
                                    px(160.0),
                                    &theme,
                                ));
                                footer.spawn(menu_button_bundle(
                                    "LobbyStartHostBtn".to_owned(),
                                    "Start Host",
                                    Some("UDP"),
                                    MenuAction::Lobby(LobbyMenuAction::StartHost),
                                    false,
                                    true,
                                    px(210.0),
                                    &theme,
                                ));
                            });
                        });

                    // JOIN TAB BODY.
                    panel
                        .spawn((
                            Name::new("LobbyJoinSection"),
                            LobbyJoinSection,
                            Node {
                                display: if lobby.active_tab == LobbyTab::Join {
                                    Display::Flex
                                } else {
                                    Display::None
                                },
                                width: percent(100),
                                flex_direction: FlexDirection::Column,
                                row_gap: px(12.0),
                                ..default()
                            },
                        ))
                        .with_children(|join| {
                            join.spawn((
                                Node {
                                    width: percent(100),
                                    padding: UiRect::all(px(14.0)),
                                    border: UiRect::all(px(theme.border_width_px)),
                                    border_radius: BorderRadius::all(CornerRadius::circular(px(
                                        theme.corner_radius_px,
                                    ))),
                                    flex_direction: FlexDirection::Column,
                                    row_gap: px(10.0),
                                    ..default()
                                },
                                BackgroundColor(theme.card_bg.to_color()),
                                BorderColor::all(theme.button_border.to_color()),
                            ))
                            .with_children(|card| {
                                card.spawn((
                                    Text::new("REMOTE SERVER ADDRESS"),
                                    theme.text_font(theme.font_size_small_px),
                                    TextColor(theme.accent_amber.to_color()),
                                    Pickable::IGNORE,
                                ));
                                card.spawn(Node {
                                    width: percent(100),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: px(10.0),
                                    ..default()
                                })
                                .with_children(|addr_row| {
                                    addr_row.spawn((
                                        Text::new("Host <ip:port>:"),
                                        theme.text_font(theme.font_size_body_px),
                                        TextColor(theme.text_secondary.to_color()),
                                        Pickable::IGNORE,
                                    ));
                                    addr_row.spawn(text_field_bundle(
                                        "LobbyJoinAddrField",
                                        TextField {
                                            id: LOBBY_JOIN_ADDR_FIELD_ID,
                                            value: lobby.join_addr.clone(),
                                            placeholder: "127.0.0.1:5000".to_owned(),
                                            max_len: 64,
                                            filter: InputFilter::HostPort,
                                        },
                                        340.0,
                                        &theme,
                                    ));
                                });
                                card.spawn((
                                    Text::new(format!(
                                        "Local mod_set_hash: {} (enforced during ClientHello)",
                                        &mod_hash_hex[..12]
                                    )),
                                    theme.text_font(theme.font_size_small_px),
                                    TextColor(theme.text_muted.to_color()),
                                    Pickable::IGNORE,
                                ));
                            });

                            join.spawn(Node {
                                width: percent(100),
                                margin: UiRect::top(px(4.0)),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|footer| {
                                footer.spawn(menu_button_bundle(
                                    "LobbyJoinBackBtn".to_owned(),
                                    "Back",
                                    Some("ESC"),
                                    MenuAction::OpenScreen(MenuScreen::Home),
                                    false,
                                    false,
                                    px(160.0),
                                    &theme,
                                ));
                                footer.spawn(menu_button_bundle(
                                    "LobbyConnectBtn".to_owned(),
                                    "Connect",
                                    Some("UDP"),
                                    MenuAction::Lobby(LobbyMenuAction::StartJoin),
                                    false,
                                    true,
                                    px(210.0),
                                    &theme,
                                ));
                            });
                        });
                });
        });
}

fn spawn_about_menu(mut commands: Commands, theme: Res<UiTheme>) {
    let version_line = format!(
        "Version v{}  |  Isometric ASCII Factory & Rival Economic Strategy",
        env!("CARGO_PKG_VERSION")
    );
    const CONTROLS_ROWS: [(&str, &str); 6] = [
        ("WASD / Arrows / MMB", "Pan isometric camera"),
        ("Scroll Wheel", "Zoom camera (0.5x - 3.5x)"),
        (
            "1 - 4 / Numpad 1 - 4",
            "Select Extractor #, Conduit =, Processor ^, Hub $",
        ),
        (
            "Left Click / Drag",
            "Place structure or drag-paint unbroken conduits",
        ),
        ("Right Click", "Demolish structure (50% credit refund)"),
        ("Esc", "Toggle pause overlay / return to previous menu"),
    ];
    let license_copy = "\
1. Source Code (MPL-2.0): Licensed under Mozilla Public License 2.0 (see LICENSE).
2. Game Assets (All Rights Reserved): Files under assets/ are Copyright (c) 2026 Apsmark; forks must remove or replace assets/ (see assets/LICENSE-ASSETS).
3. Reserved Trademarks: 'Apsmark' and 'Chokeprice' marks and branding remain reserved (see TRADEMARKS.md).";

    commands
        .spawn((
            screen_backdrop_bundle("AboutMenuRoot", &theme, false, None),
            AboutMenuRoot,
            DespawnOnExit(MenuScreen::About),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle("AboutPanel", &theme, 740.0, 14.0))
                .with_children(|panel| {
                    panel.spawn((
                        Name::new("AboutTitle"),
                        Text::new("ABOUT CHOKEPRICE"),
                        theme.text_font(theme.font_size_heading_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn((
                        Name::new("AboutVersionText"),
                        Text::new(version_line),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.text_secondary.to_color()),
                        Pickable::IGNORE,
                    ));

                    panel
                        .spawn((
                            Name::new("AboutControlsSection"),
                            Node {
                                width: percent(100),
                                padding: UiRect::all(px(14.0)),
                                border: UiRect::all(px(theme.border_width_px)),
                                border_radius: BorderRadius::all(CornerRadius::circular(px(
                                    theme.corner_radius_px
                                ))),
                                flex_direction: FlexDirection::Column,
                                row_gap: px(6.0),
                                ..default()
                            },
                            BackgroundColor(theme.card_bg.to_color()),
                            BorderColor::all(theme.button_border.to_color()),
                        ))
                        .with_children(|card| {
                            card.spawn((
                                Text::new("CONTROLS"),
                                theme.text_font(theme.font_size_small_px),
                                TextColor(theme.accent_amber.to_color()),
                                Pickable::IGNORE,
                            ));
                            for (binding, action) in CONTROLS_ROWS {
                                card.spawn((
                                    Node {
                                        width: percent(100),
                                        flex_direction: FlexDirection::Row,
                                        column_gap: px(12.0),
                                        ..default()
                                    },
                                    children![
                                        (
                                            Node {
                                                width: px(195.0),
                                                ..default()
                                            },
                                            Text::new(binding),
                                            theme.text_font(theme.font_size_small_px),
                                            TextColor(theme.text_secondary.to_color()),
                                            Pickable::IGNORE,
                                        ),
                                        (
                                            Text::new(action),
                                            theme.text_font(theme.font_size_small_px),
                                            TextColor(theme.text_primary.to_color()),
                                            Pickable::IGNORE,
                                        ),
                                    ],
                                ));
                            }
                        });

                    panel
                        .spawn((
                            Name::new("AboutLicenseSection"),
                            Node {
                                width: percent(100),
                                padding: UiRect::all(px(14.0)),
                                border: UiRect::all(px(theme.border_width_px)),
                                border_radius: BorderRadius::all(CornerRadius::circular(px(
                                    theme.corner_radius_px
                                ))),
                                flex_direction: FlexDirection::Column,
                                row_gap: px(6.0),
                                ..default()
                            },
                            BackgroundColor(theme.card_bg.to_color()),
                            BorderColor::all(theme.button_border.to_color()),
                        ))
                        .with_children(|card| {
                            card.spawn((
                                Text::new("THREE-LAYER LICENSING & TRADEMARKS"),
                                theme.text_font(theme.font_size_small_px),
                                TextColor(theme.accent_amber.to_color()),
                                Pickable::IGNORE,
                            ));
                            card.spawn((
                                Text::new(license_copy),
                                theme.text_font(theme.font_size_small_px),
                                TextColor(theme.text_primary.to_color()),
                                Pickable::IGNORE,
                            ));
                        });

                    panel.spawn(menu_button_bundle(
                        "AboutBackBtn".to_owned(),
                        "Back",
                        Some("ESC"),
                        MenuAction::OpenScreen(MenuScreen::Home),
                        false,
                        false,
                        px(180.0),
                        &theme,
                    ));
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn spawn_mods_menu(
    mut commands: Commands,
    theme: Res<UiTheme>,
    assets_dir: Res<AssetsRootDir>,
    mods_root: Option<Res<ModsRootDir>>,
    user_dirs: Option<Res<UserDirs>>,
    dev_mods: Option<Res<DevModsDir>>,
    mut mod_registry: ResMut<ModRegistry>,
    mut draft: ResMut<ModsDraft>,
    toast: Res<HudToast>,
) {
    let roots = resolve_mod_roots(
        mods_root.as_deref(),
        user_dirs.as_deref(),
        dev_mods.as_deref(),
    );
    let _ = mod_registry.rescan(&assets_dir.0, &roots);
    *draft = ModsDraft::from_registry(&mod_registry);
    if !mod_registry.last_warnings().is_empty() {
        draft.status_message = Some((mod_registry.last_warnings().join(" | "), false));
    }

    commands
        .spawn((
            screen_backdrop_bundle("ModsMenuRoot", &theme, false, None),
            ModsMenuRoot,
            DespawnOnExit(MenuScreen::Mods),
        ))
        .with_children(|root| {
            populate_mods_menu_panel(root, &theme, &mod_registry, &draft, &toast);
        });
}

fn populate_mods_menu_panel(
    root: &mut ChildSpawnerCommands,
    theme: &UiTheme,
    mod_registry: &ModRegistry,
    draft: &ModsDraft,
    toast: &HudToast,
) {
    let hash_summary = format_mods_hash_line(mod_registry, draft);
    let (status_display, status_vis, status_text, status_color) = match &draft.status_message {
        Some((msg, is_err)) => (
            Display::Flex,
            Visibility::Visible,
            msg.clone(),
            if *is_err {
                theme.accent_danger.to_color()
            } else {
                theme.accent_ok.to_color()
            },
        ),
        None => (
            Display::None,
            Visibility::Hidden,
            String::new(),
            theme.accent_amber.to_color(),
        ),
    };

    root.spawn(panel_frame_bundle("ModsPanel", theme, 820.0, 10.0))
        .with_children(|panel| {
            panel.spawn((
                Name::new("ModsTitle"),
                Text::new("MOD MANAGER"),
                theme.text_font(theme.font_size_heading_px),
                TextColor(theme.text_title.to_color()),
                Pickable::IGNORE,
            ));
            panel.spawn((
                Name::new("ModsSubtitle"),
                Text::new(
                    "Enable, disable, and reorder RON data packs. Changes take effect on Apply.",
                ),
                theme.text_font(theme.font_size_small_px),
                TextColor(theme.text_secondary.to_color()),
                Pickable::IGNORE,
            ));
            panel.spawn(menu_toast_banner_bundle(theme, toast));
            panel.spawn((
                Name::new("ModsHashText"),
                ModsHashText,
                Text::new(hash_summary),
                theme.text_font(theme.font_size_small_px),
                TextColor(theme.accent_amber.to_color()),
                Pickable::IGNORE,
            ));
            panel.spawn((
                Name::new("ModsStatusText"),
                ModsStatusText,
                status_vis,
                Node {
                    display: status_display,
                    ..default()
                },
                Text::new(status_text),
                theme.text_font(theme.font_size_small_px),
                TextColor(status_color),
                Pickable::IGNORE,
            ));
            panel
                .spawn((
                    Name::new("ModsListContainer"),
                    ModsListContainer,
                    Node {
                        width: percent(100),
                        max_height: px(360.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(8.0),
                        overflow: Overflow::scroll_y(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|list| {
                    populate_mods_list_children(list, mod_registry, draft, theme);
                });

            panel
                .spawn(Node {
                    width: percent(100),
                    margin: UiRect::top(px(4.0)),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: px(10.0),
                    ..default()
                })
                .with_children(|footer| {
                    footer.spawn(menu_button_bundle(
                        "ModsBackBtn".to_owned(),
                        "Back",
                        Some("ESC"),
                        MenuAction::OpenScreen(MenuScreen::Home),
                        false,
                        false,
                        px(150.0),
                        theme,
                    ));
                    footer
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: px(10.0),
                            ..default()
                        })
                        .with_children(|right_btns| {
                            right_btns.spawn(menu_button_bundle(
                                "ModsRefreshBtn".to_owned(),
                                "Refresh",
                                None,
                                MenuAction::Mods(ModsMenuAction::Refresh),
                                false,
                                false,
                                px(140.0),
                                theme,
                            ));
                            right_btns.spawn(menu_button_bundle(
                                "ModsApplyBtn".to_owned(),
                                "Apply Mods",
                                None,
                                MenuAction::Mods(ModsMenuAction::Apply),
                                false,
                                true,
                                px(180.0),
                                theme,
                            ));
                        });
                });
        });
}

fn format_mods_hash_line(mod_registry: &ModRegistry, draft: &ModsDraft) -> String {
    let active_hex = blake3_hex(&mod_registry.mod_set_hash());
    let draft_hash = draft.preview_mod_set_hash();
    let draft_hex = blake3_hex(&draft_hash);
    if draft_hash == mod_registry.mod_set_hash() {
        format!(
            "Active mod_set_hash: {}  ({} enabled)",
            &active_hex[..12],
            mod_registry.enabled_order().len()
        )
    } else {
        format!(
            "Active mod_set_hash: {}  |  Pending draft: {} (click Apply)",
            &active_hex[..12],
            &draft_hex[..12]
        )
    }
}

fn populate_mods_list_children(
    list: &mut ChildSpawnerCommands,
    mod_registry: &ModRegistry,
    draft: &ModsDraft,
    theme: &UiTheme,
) {
    if draft.entries.is_empty() {
        list.spawn((
            Name::new("ModsEmptyNotice"),
            Text::new(
                "No mods discovered. Place mod folders containing mod.ron in your mods directory.",
            ),
            theme.text_font(theme.font_size_body_px),
            TextColor(theme.text_muted.to_color()),
            Pickable::IGNORE,
        ));
        return;
    }

    let total = draft.entries.len();
    for (idx, entry) in draft.entries.iter().enumerate() {
        let is_valid = entry.status.is_valid();
        let is_applied = is_valid && mod_registry.is_enabled(&entry.id);
        let status_badge = match &entry.status {
            ModValidationStatus::Valid if is_applied => "ACTIVE",
            ModValidationStatus::Valid => "VALID",
            ModValidationStatus::Invalid(_) => "INVALID",
        };
        let status_color = match &entry.status {
            ModValidationStatus::Valid if is_applied => theme.accent_ok.to_color(),
            ModValidationStatus::Valid => theme.text_secondary.to_color(),
            ModValidationStatus::Invalid(_) => theme.accent_danger.to_color(),
        };
        let author_label = if entry.author.trim().is_empty() {
            "Unknown"
        } else {
            entry.author.as_str()
        };
        let title_line = format!(
            "{}  v{}  by {}  [{} | {}]",
            entry.name, entry.version, author_label, entry.source_label, status_badge
        );
        let detail_line = match &entry.status {
            ModValidationStatus::Valid if entry.description.trim().is_empty() => {
                format!("ID: {}", entry.id)
            }
            ModValidationStatus::Valid => format!("{} ({})", entry.description, entry.id),
            ModValidationStatus::Invalid(err) => format!("Broken mod: {err}"),
        };
        let detail_color = if is_valid {
            theme.text_muted.to_color()
        } else {
            theme.accent_danger.to_color()
        };

        list.spawn((
            Name::new(format!("ModRow_{}", entry.folder_name)),
            Node {
                width: percent(100),
                padding: UiRect::axes(px(12.0), px(8.0)),
                border: UiRect::all(px(theme.border_width_px)),
                border_radius: BorderRadius::all(CornerRadius::circular(
                    px(theme.corner_radius_px),
                )),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                column_gap: px(10.0),
                ..default()
            },
            BackgroundColor(if entry.enabled {
                theme.card_selected_bg.to_color()
            } else {
                theme.card_bg.to_color()
            }),
            BorderColor::all(if !is_valid {
                theme.accent_danger.to_color()
            } else if entry.enabled {
                theme.card_selected_border.to_color()
            } else {
                theme.button_border.to_color()
            }),
            Pickable::IGNORE,
            children![
                (
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(3.0),
                        flex_shrink: 1.0,
                        ..default()
                    },
                    Pickable::IGNORE,
                    children![
                        (
                            Text::new(title_line),
                            theme.text_font(theme.font_size_body_px),
                            TextColor(status_color),
                            Pickable::IGNORE,
                        ),
                        (
                            Text::new(detail_line),
                            theme.text_font(theme.font_size_small_px),
                            TextColor(detail_color),
                            Pickable::IGNORE,
                        ),
                    ],
                ),
                (
                    Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(6.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                    children![
                        menu_button_bundle(
                            format!("ModToggleBtn_{}", entry.id),
                            if entry.enabled { "Enabled" } else { "Disabled" },
                            None,
                            MenuAction::Mods(ModsMenuAction::ToggleMod(entry.id.clone())),
                            !is_valid,
                            entry.enabled,
                            px(108.0),
                            theme,
                        ),
                        menu_button_bundle(
                            format!("ModUpBtn_{}", entry.id),
                            "Up",
                            None,
                            MenuAction::Mods(ModsMenuAction::MoveUp(entry.id.clone())),
                            idx == 0,
                            false,
                            px(64.0),
                            theme,
                        ),
                        menu_button_bundle(
                            format!("ModDownBtn_{}", entry.id),
                            "Down",
                            None,
                            MenuAction::Mods(ModsMenuAction::MoveDown(entry.id.clone())),
                            idx + 1 >= total,
                            false,
                            px(76.0),
                            theme,
                        ),
                    ],
                ),
            ],
        ));
    }
}

fn dispatch_mods_actions(mut actions: MessageReader<MenuAction>, mut ctx: ModsDispatchCtx<'_>) {
    for action in actions.read() {
        let MenuAction::Mods(mods_action) = action else {
            continue;
        };
        ctx.focused.0 = None;
        match mods_action {
            ModsMenuAction::ToggleMod(id) => {
                if let Some(entry) = ctx.draft.entries.iter_mut().find(|e| e.id == *id) {
                    if !entry.status.is_valid() {
                        let err = format!(
                            "Cannot enable invalid mod '{}': {}",
                            entry.name,
                            entry.status.error().unwrap_or("invalid manifest")
                        );
                        ctx.draft.status_message = Some((err.clone(), true));
                        ctx.toast.error(err);
                    } else {
                        entry.enabled = !entry.enabled;
                        ctx.draft.status_message = None;
                        ctx.draft.dirty_list = true;
                    }
                }
            }
            ModsMenuAction::MoveUp(id) => {
                if let Some(idx) = ctx.draft.entries.iter().position(|e| e.id == *id)
                    && idx > 0
                {
                    ctx.draft.entries.swap(idx, idx - 1);
                    ctx.draft.status_message = None;
                    ctx.draft.dirty_list = true;
                }
            }
            ModsMenuAction::MoveDown(id) => {
                if let Some(idx) = ctx.draft.entries.iter().position(|e| e.id == *id)
                    && idx + 1 < ctx.draft.entries.len()
                {
                    ctx.draft.entries.swap(idx, idx + 1);
                    ctx.draft.status_message = None;
                    ctx.draft.dirty_list = true;
                }
            }
            ModsMenuAction::Refresh => {
                let roots = resolve_mod_roots(
                    ctx.mods_root.as_deref(),
                    ctx.user_dirs.as_deref(),
                    ctx.dev_mods.as_deref(),
                );
                let new_theme = ctx.mods.rescan(&ctx.assets_dir.0, &roots);
                *ctx.theme = new_theme;
                ctx.session_config.ruleset = ctx.mods.merged_ruleset();
                ctx.session_config.required_mod_set_hash = ctx.mods.mod_set_hash();
                refresh_catalog_from_env(
                    ctx.saves_root.as_deref(),
                    ctx.user_dirs.as_deref(),
                    Some(&ctx.mods),
                    &mut ctx.catalog,
                );
                *ctx.draft = ModsDraft::from_registry(&ctx.mods);
                ctx.draft.status_message = Some(("Rescanned mod directories.".to_owned(), false));
                ctx.draft.rebuild_panel = true;
            }
            ModsMenuAction::Apply => {
                let candidate_order = ctx.draft.candidate_enabled_ids();
                let enabled_file = resolve_mods_enabled_file(ctx.user_dirs.as_deref());
                match ctx.mods.apply_selection(
                    candidate_order,
                    &ctx.assets_dir.0,
                    enabled_file.as_deref(),
                ) {
                    Ok(new_theme) => {
                        *ctx.theme = new_theme;
                        ctx.session_config.ruleset = ctx.mods.merged_ruleset();
                        ctx.session_config.required_mod_set_hash = ctx.mods.mod_set_hash();
                        refresh_catalog_from_env(
                            ctx.saves_root.as_deref(),
                            ctx.user_dirs.as_deref(),
                            Some(&ctx.mods),
                            &mut ctx.catalog,
                        );
                        *ctx.draft = ModsDraft::from_registry(&ctx.mods);
                        let msg = format!(
                            "Applied {} mod(s) | mod_set_hash {}",
                            ctx.mods.enabled_order().len(),
                            &blake3_hex(&ctx.mods.mod_set_hash())[..12]
                        );
                        ctx.draft.status_message = Some((msg.clone(), false));
                        ctx.draft.rebuild_panel = true;
                        ctx.toast.info(msg);
                    }
                    Err(err) => {
                        ctx.draft.status_message = Some((err.clone(), true));
                        ctx.toast.error(err);
                    }
                }
            }
        }
    }
}

type ModsHashTextFilter = (
    With<ModsHashText>,
    Without<ModsStatusText>,
    Without<TextFieldValueText>,
);
type ModsStatusTextFilter = (
    With<ModsStatusText>,
    Without<ModsHashText>,
    Without<TextFieldValueText>,
);

#[allow(clippy::too_many_arguments)]
fn sync_mods_visuals(
    mut commands: Commands,
    mut draft: ResMut<ModsDraft>,
    mod_registry: Res<ModRegistry>,
    theme: Res<UiTheme>,
    toast: Res<HudToast>,
    roots_q: Query<(Entity, Option<&Children>), With<ModsMenuRoot>>,
    containers_q: Query<(Entity, Option<&Children>), With<ModsListContainer>>,
    mut hash_q: Query<&mut Text, ModsHashTextFilter>,
    mut status_q: Query<
        (&mut Node, &mut Text, &mut TextColor, &mut Visibility),
        ModsStatusTextFilter,
    >,
) {
    if !draft.is_changed() && !mod_registry.is_changed() {
        return;
    }

    if draft.rebuild_panel {
        draft.rebuild_panel = false;
        draft.dirty_list = false;
        for (root_entity, children) in &roots_q {
            if let Some(children) = children {
                for child in children.iter() {
                    commands.entity(child).try_despawn();
                }
            }
            commands.entity(root_entity).with_children(|root| {
                populate_mods_menu_panel(root, &theme, &mod_registry, &draft, &toast);
            });
        }
        return;
    }

    if draft.dirty_list {
        draft.dirty_list = false;
        for (entity, children) in &containers_q {
            if let Some(children) = children {
                for child in children.iter() {
                    commands.entity(child).try_despawn();
                }
            }
            commands.entity(entity).with_children(|list| {
                populate_mods_list_children(list, &mod_registry, &draft, &theme);
            });
        }
    }

    let hash_summary = format_mods_hash_line(&mod_registry, &draft);
    for mut text in &mut hash_q {
        **text = hash_summary.clone();
    }

    for (mut node, mut text, mut color, mut vis) in &mut status_q {
        match &draft.status_message {
            Some((msg, is_err)) => {
                node.display = Display::Flex;
                **text = msg.clone();
                color.0 = if *is_err {
                    theme.accent_danger.to_color()
                } else {
                    theme.accent_ok.to_color()
                };
                *vis = Visibility::Visible;
            }
            None => {
                node.display = Display::None;
                text.clear();
                *vis = Visibility::Hidden;
            }
        }
    }
}

fn handle_main_menu_escape(
    keys: Res<ButtonInput<KeyCode>>,
    esc_intercepted: Res<UiEscIntercepted>,
    menu_screen: Res<State<MenuScreen>>,
    mut next_menu_screen: ResMut<NextState<MenuScreen>>,
    mut focused: ResMut<FocusedField>,
) {
    if !keys.just_pressed(KeyCode::Escape) || esc_intercepted.0 {
        return;
    }
    if *menu_screen.get() != MenuScreen::Home {
        focused.0 = None;
        next_menu_screen.set_if_different(MenuScreen::Home);
    }
}

fn dispatch_menu_actions(
    mut commands: Commands,
    mut actions: MessageReader<MenuAction>,
    mut ctx: MenuDispatchCtx<'_, '_>,
    mut net: NetShutdownQueries<'_, '_>,
) {
    for action in actions.read() {
        match action {
            MenuAction::ContinueLatestSave
            | MenuAction::Saves(_)
            | MenuAction::Settings(_)
            | MenuAction::Lobby(_)
            | MenuAction::Mods(_) => {}
            MenuAction::OpenScreen(screen) => {
                ctx.focused.0 = None;
                if *ctx.app_state.get() == AppState::MainMenu
                    && let Some(ref mut next) = ctx.next_menu_screen
                {
                    next.set_if_different(*screen);
                }
            }
            MenuAction::SelectPlanet(idx) => {
                if let Some(seed_str) = ctx
                    .new_game
                    .planets
                    .get(*idx)
                    .map(|entry| entry.profile.seed.to_string())
                {
                    ctx.new_game.selected_idx = *idx;
                    ctx.new_game.seed_error = None;
                    set_seed_field(&mut ctx.fields, &seed_str);
                }
            }
            MenuAction::RandomizeSeed => {
                let next_seed = generate_random_seed(&mut ctx.new_game.rng_counter);
                ctx.new_game.seed_error = None;
                set_seed_field(&mut ctx.fields, &next_seed.to_string());
            }
            MenuAction::StartSoloGame => handle_start_solo_game(&mut ctx),
            MenuAction::ResumeGame => {
                *ctx.pause_sub_panel = PauseSubPanel::None;
                if let Some(ref mut next) = ctx.next_play_state {
                    next.set_if_different(PlayState::Running);
                }
            }
            MenuAction::PauseSaveGame => {
                let is_join = matches!(net.session.mode, SessionMode::Join { .. });
                if is_join {
                    ctx.toast.error("Only the Host or Solo player can save");
                } else {
                    *ctx.pause_sub_panel = PauseSubPanel::SaveGame;
                }
            }
            MenuAction::PauseLoadGame => {
                if net.session.is_networked() {
                    ctx.toast.error("Load Game is only available in Solo mode");
                } else {
                    *ctx.pause_sub_panel = PauseSubPanel::LoadGame;
                }
            }
            MenuAction::PauseSettings => *ctx.pause_sub_panel = PauseSubPanel::Settings,
            MenuAction::ClosePauseSubPanel => *ctx.pause_sub_panel = PauseSubPanel::None,
            MenuAction::ReturnToMainMenu => {
                ctx.focused.0 = None;
                *ctx.pause_sub_panel = PauseSubPanel::None;
                ctx.next_app_state.set_if_different(AppState::MainMenu);
            }
            MenuAction::ExitToDesktop => {
                ctx.focused.0 = None;
                *ctx.pause_sub_panel = PauseSubPanel::None;
                shutdown_active_network_session(&mut commands, &mut net);
                ctx.app_exit.write(AppExit::Success);
            }
        }
    }
}

fn handle_start_solo_game(ctx: &mut MenuDispatchCtx<'_, '_>) {
    let Some(entry) = ctx.new_game.selected_planet() else {
        return;
    };
    let mut profile = entry.profile.clone();

    let raw_seed = ctx
        .fields
        .iter()
        .find(|f| f.id == SEED_FIELD_ID)
        .map(|f| f.value.trim().to_owned())
        .unwrap_or_default();

    if !raw_seed.is_empty() {
        match raw_seed.parse::<u64>() {
            Ok(parsed) => profile.seed = parsed,
            Err(_) => {
                ctx.new_game.seed_error =
                    Some("Seed must be an integer between 0 and 18446744073709551615".to_owned());
                return;
            }
        }
    }

    if let Err(err) = profile.validate() {
        ctx.new_game.seed_error = Some(format!("Invalid planet configuration: {err}"));
        return;
    }

    ctx.new_game.seed_error = None;
    ctx.focused.0 = None;
    let ruleset = ctx.mods.as_deref().map_or_else(
        sim_core::RulesetConfig::vanilla,
        ModRegistry::merged_ruleset,
    );
    let mod_hash = ctx
        .mods
        .as_deref()
        .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
    *ctx.session_config = ActiveSessionConfig::solo_profile_with_mods(profile, ruleset, mod_hash);
    ctx.next_app_state.set_if_different(AppState::InGame);
}

fn dispatch_lobby_actions(
    mut actions: MessageReader<MenuAction>,
    mut ctx: LobbyDispatchCtx<'_, '_>,
) {
    for action in actions.read() {
        let MenuAction::Lobby(lobby_action) = action else {
            continue;
        };
        match lobby_action {
            LobbyMenuAction::SelectTab(tab) => {
                ctx.focused.0 = None;
                ctx.lobby.active_tab = *tab;
                ctx.lobby.status_error = None;
            }
            LobbyMenuAction::SelectHostWorldMode(mode) => {
                ctx.focused.0 = None;
                ctx.lobby.host_world_mode = *mode;
                ctx.lobby.status_error = None;
            }
            LobbyMenuAction::SelectHostPlanet(idx) => {
                if let Some(seed_str) = ctx
                    .lobby
                    .planets
                    .get(*idx)
                    .map(|entry| entry.profile.seed.to_string())
                {
                    ctx.lobby.selected_planet_idx = *idx;
                    ctx.lobby.host_seed = seed_str.clone();
                    ctx.lobby.status_error = None;
                    set_field_by_id(&mut ctx.fields, LOBBY_HOST_SEED_FIELD_ID, &seed_str);
                }
            }
            LobbyMenuAction::RandomizeHostSeed => {
                let next_seed = generate_random_seed(&mut ctx.lobby.rng_counter).to_string();
                ctx.lobby.host_seed = next_seed.clone();
                ctx.lobby.status_error = None;
                set_field_by_id(&mut ctx.fields, LOBBY_HOST_SEED_FIELD_ID, &next_seed);
            }
            LobbyMenuAction::SelectHostSave(idx) => {
                if *idx < ctx.catalog.entries.len() {
                    ctx.lobby.selected_save_idx = *idx;
                    ctx.lobby.status_error = None;
                }
            }
            LobbyMenuAction::StartHost => handle_start_host(&mut ctx),
            LobbyMenuAction::StartJoin => handle_start_join(&mut ctx),
            LobbyMenuAction::CancelConnecting => {
                if *ctx.app_state.get() == AppState::Connecting {
                    ctx.focused.0 = None;
                    let reason = cancel_reason(&ctx.session_config);
                    abort_connecting_to_multiplayer(
                        reason,
                        &mut ctx.notice,
                        &mut ctx.toast,
                        &mut ctx.next_app_state,
                        ctx.next_menu_screen.as_deref_mut(),
                    );
                }
            }
        }
    }
}

fn read_lobby_field(ctx: &LobbyDispatchCtx<'_, '_>, id: &'static str, fallback: &str) -> String {
    ctx.fields
        .iter()
        .find(|f| f.id == id)
        .map_or_else(|| fallback.to_owned(), |f| f.value.clone())
}

fn set_lobby_error(ctx: &mut LobbyDispatchCtx<'_, '_>, msg: impl Into<String>) {
    let text = msg.into();
    ctx.lobby.status_error = Some(text.clone());
    ctx.toast.error(text);
}

fn validate_lobby_player_name(raw: &str) -> Result<String, String> {
    let trimmed = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        return Err("Player callsign must not be empty".to_owned());
    }
    Ok(sanitize_peer_name(trimmed, PlayerId(1)))
}

fn persist_lobby_settings(ctx: &mut LobbyDispatchCtx<'_, '_>) {
    ctx.settings.multiplayer = ctx.settings.multiplayer.clone().sanitized();
    if let Some(ref dirs) = ctx.user_dirs
        && let Err(err) = ctx.settings.persist(dirs)
    {
        warn!("Failed to persist multiplayer settings: {err}");
    }
}

fn handle_start_host(ctx: &mut LobbyDispatchCtx<'_, '_>) {
    let raw_name = read_lobby_field(ctx, LOBBY_NAME_FIELD_ID, &ctx.lobby.player_name);
    let clean_name = match validate_lobby_player_name(&raw_name) {
        Ok(name) => name,
        Err(err) => {
            set_lobby_error(ctx, err);
            return;
        }
    };
    ctx.lobby.player_name = clean_name.clone();

    let raw_port = read_lobby_field(ctx, LOBBY_HOST_PORT_FIELD_ID, &ctx.lobby.host_port);
    let port: u16 = match raw_port.trim().parse::<u16>() {
        Ok(p) if p > 0 => p,
        _ => {
            set_lobby_error(ctx, "Host UDP port must be an integer between 1 and 65535");
            return;
        }
    };
    ctx.lobby.host_port = port.to_string();

    let session_config = match ctx.lobby.host_world_mode {
        HostWorldMode::NewPlanet => {
            let Some(entry) = ctx.lobby.selected_planet() else {
                set_lobby_error(ctx, "Select a valid planet profile before hosting");
                return;
            };
            let mut profile = entry.profile.clone();
            let raw_seed = read_lobby_field(ctx, LOBBY_HOST_SEED_FIELD_ID, &ctx.lobby.host_seed);
            if !raw_seed.trim().is_empty() {
                match raw_seed.trim().parse::<u64>() {
                    Ok(parsed) => profile.seed = parsed,
                    Err(_) => {
                        set_lobby_error(
                            ctx,
                            "Seed must be an integer between 0 and 18446744073709551615",
                        );
                        return;
                    }
                }
            }
            if let Err(err) = profile.validate() {
                set_lobby_error(ctx, format!("Invalid planet configuration: {err}"));
                return;
            }
            let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
            let ruleset = ctx.mods.as_deref().map_or_else(
                sim_core::RulesetConfig::vanilla,
                ModRegistry::merged_ruleset,
            );
            let mod_hash = ctx
                .mods
                .as_deref()
                .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
            ActiveSessionConfig::host_profile_with_mods(
                profile,
                bind_addr,
                clean_name.clone(),
                ruleset,
                mod_hash,
            )
        }
        HostWorldMode::SavedSlot => {
            let Some(saves_dir) =
                resolve_active_saves_dir(ctx.saves_root.as_deref(), ctx.user_dirs.as_deref())
            else {
                set_lobby_error(ctx, "Saves directory is unavailable");
                return;
            };
            let Some(entry) = ctx
                .catalog
                .entries
                .get(ctx.lobby.selected_save_idx)
                .cloned()
            else {
                set_lobby_error(ctx, "Select a valid .cpsave slot before hosting");
                return;
            };
            let local_mods = ctx
                .mods
                .as_deref()
                .map_or(&[][..], ModRegistry::active_stamps);
            match load_slot(&saves_dir, &entry.slot, local_mods) {
                Ok((header, world, mod_warning)) => {
                    let mod_hash = compute_mod_set_hash(&header.active_mods);
                    if let Some(warning) = mod_warning {
                        warn!("{}", warning.message);
                        ctx.toast.warn(warning.message);
                    }
                    let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
                    ActiveSessionConfig::host_world(
                        world.profile().clone(),
                        world,
                        bind_addr,
                        clean_name.clone(),
                        mod_hash,
                    )
                }
                Err(err) => {
                    *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);
                    set_lobby_error(ctx, format!("Failed to load '{}': {err}", entry.slot));
                    return;
                }
            }
        }
    };

    let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    if let Err(err) = check_udp_port_bindable(bind_addr) {
        set_lobby_error(ctx, format!("UDP port {port} is unavailable: {err}"));
        return;
    }

    ctx.settings.multiplayer.player_name = clean_name;
    ctx.settings.multiplayer.default_port = port;
    persist_lobby_settings(ctx);

    ctx.lobby.status_error = None;
    ctx.notice.0 = None;
    ctx.focused.0 = None;
    *ctx.session_config = session_config;
    ctx.next_app_state.set_if_different(AppState::InGame);
}

fn handle_start_join(ctx: &mut LobbyDispatchCtx<'_, '_>) {
    let raw_name = read_lobby_field(ctx, LOBBY_NAME_FIELD_ID, &ctx.lobby.player_name);
    let clean_name = match validate_lobby_player_name(&raw_name) {
        Ok(name) => name,
        Err(err) => {
            set_lobby_error(ctx, err);
            return;
        }
    };
    ctx.lobby.player_name = clean_name.clone();

    let raw_addr = read_lobby_field(ctx, LOBBY_JOIN_ADDR_FIELD_ID, &ctx.lobby.join_addr);
    let server_addr = match resolve_join_server_addr(&raw_addr) {
        Ok(addr) => addr,
        Err(err) => {
            set_lobby_error(ctx, err);
            return;
        }
    };
    let trimmed_addr = raw_addr.trim().to_owned();
    ctx.lobby.join_addr = trimmed_addr.clone();

    ctx.settings.multiplayer.player_name = clean_name.clone();
    ctx.settings.multiplayer.last_join_addr = trimmed_addr;
    persist_lobby_settings(ctx);

    ctx.lobby.status_error = None;
    ctx.notice.0 = None;
    ctx.focused.0 = None;
    let default_profile = ctx.session_config.default_profile.clone();
    let mod_hash = ctx
        .mods
        .as_deref()
        .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
    *ctx.session_config = ActiveSessionConfig::join_with_mods(
        default_profile,
        server_addr,
        clean_name,
        generate_client_id(),
        mod_hash,
    );
    ctx.next_app_state.set_if_different(AppState::Connecting);
}

fn set_field_by_id(
    fields: &mut Query<'_, '_, &'static mut TextField>,
    id: &'static str,
    val: &str,
) {
    for mut field in fields.iter_mut() {
        if field.id == id {
            field.value = val.to_owned();
        }
    }
}

fn set_seed_field(fields: &mut Query<'_, '_, &'static mut TextField>, value: &str) {
    set_field_by_id(fields, SEED_FIELD_ID, value);
}

fn generate_random_seed(counter: &mut u64) -> u64 {
    *counter = counter.wrapping_add(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut z = nanos ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

type PlanetStatsFilter = (
    With<PlanetStatsText>,
    Without<SeedValidationText>,
    Without<TextFieldValueText>,
);
type SeedValidationFilter = (
    With<SeedValidationText>,
    Without<PlanetStatsText>,
    Without<TextFieldValueText>,
);

fn sync_new_game_visuals(
    new_game: Res<NewGameState>,
    mut options: Query<(&PlanetListOption, &mut ButtonSelected)>,
    mut stats_q: Query<&mut Text, PlanetStatsFilter>,
    mut error_q: Query<(&mut Text, &mut Visibility), SeedValidationFilter>,
) {
    if !new_game.is_changed() {
        return;
    }

    for (option, mut selected) in &mut options {
        let should_select = option.0 == new_game.selected_idx;
        if selected.0 != should_select {
            selected.0 = should_select;
        }
    }

    if let Some(entry) = new_game.selected_planet()
        && let Ok(mut text) = stats_q.single_mut()
    {
        **text = format_planet_stats(entry);
    }

    if let Ok((mut err_text, mut vis)) = error_q.single_mut() {
        match &new_game.seed_error {
            Some(msg) => {
                **err_text = msg.clone();
                *vis = Visibility::Visible;
            }
            None => {
                err_text.clear();
                *vis = Visibility::Hidden;
            }
        }
    }
}

type LobbyHostSectionFilter = (
    With<LobbyHostSection>,
    Without<LobbyJoinSection>,
    Without<HostNewPlanetSection>,
    Without<HostSavedSlotSection>,
    Without<LobbyErrorBanner>,
);
type LobbyJoinSectionFilter = (
    With<LobbyJoinSection>,
    Without<LobbyHostSection>,
    Without<HostNewPlanetSection>,
    Without<HostSavedSlotSection>,
    Without<LobbyErrorBanner>,
);
type HostNewPlanetSectionFilter = (
    With<HostNewPlanetSection>,
    Without<LobbyHostSection>,
    Without<LobbyJoinSection>,
    Without<HostSavedSlotSection>,
    Without<LobbyErrorBanner>,
);
type HostSavedSlotSectionFilter = (
    With<HostSavedSlotSection>,
    Without<LobbyHostSection>,
    Without<LobbyJoinSection>,
    Without<HostNewPlanetSection>,
    Without<LobbyErrorBanner>,
);
type LobbyErrorBannerFilter = (
    With<LobbyErrorBanner>,
    Without<LobbyHostSection>,
    Without<LobbyJoinSection>,
    Without<HostNewPlanetSection>,
    Without<HostSavedSlotSection>,
);
type HostStatsTextFilter = (
    With<HostPlanetStatsText>,
    Without<LobbyErrorBannerText>,
    Without<TextFieldValueText>,
);
type LobbyErrorTextFilter = (
    With<LobbyErrorBannerText>,
    Without<HostPlanetStatsText>,
    Without<TextFieldValueText>,
);

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_multiplayer_visuals(
    mut lobby: ResMut<LobbyDraft>,
    fields_q: Query<&TextField, Changed<TextField>>,
    mut tab_btns: Query<(&LobbyTabButton, &mut ButtonSelected)>,
    mut mode_btns: Query<(&HostModeButton, &mut ButtonSelected), Without<LobbyTabButton>>,
    mut planet_btns: Query<
        (&HostPlanetOption, &mut ButtonSelected),
        (Without<LobbyTabButton>, Without<HostModeButton>),
    >,
    mut save_btns: Query<
        (&HostSaveOption, &mut ButtonSelected),
        (
            Without<LobbyTabButton>,
            Without<HostModeButton>,
            Without<HostPlanetOption>,
        ),
    >,
    mut host_sec_q: Query<&mut Node, LobbyHostSectionFilter>,
    mut join_sec_q: Query<&mut Node, LobbyJoinSectionFilter>,
    mut new_planet_sec_q: Query<&mut Node, HostNewPlanetSectionFilter>,
    mut saved_slot_sec_q: Query<&mut Node, HostSavedSlotSectionFilter>,
    mut err_banner_q: Query<(&mut Node, &mut Visibility), LobbyErrorBannerFilter>,
    mut stats_q: Query<&mut Text, HostStatsTextFilter>,
    mut err_text_q: Query<&mut Text, LobbyErrorTextFilter>,
) {
    for field in &fields_q {
        match field.id {
            LOBBY_NAME_FIELD_ID => lobby.player_name = field.value.clone(),
            LOBBY_HOST_PORT_FIELD_ID => lobby.host_port = field.value.clone(),
            LOBBY_HOST_SEED_FIELD_ID => lobby.host_seed = field.value.clone(),
            LOBBY_JOIN_ADDR_FIELD_ID => lobby.join_addr = field.value.clone(),
            _ => {}
        }
    }

    if !lobby.is_changed() {
        return;
    }

    for (tab, mut selected) in &mut tab_btns {
        let active = tab.0 == lobby.active_tab;
        if selected.0 != active {
            selected.0 = active;
        }
    }
    for (mode, mut selected) in &mut mode_btns {
        let active = mode.0 == lobby.host_world_mode;
        if selected.0 != active {
            selected.0 = active;
        }
    }
    for (opt, mut selected) in &mut planet_btns {
        let active = opt.0 == lobby.selected_planet_idx;
        if selected.0 != active {
            selected.0 = active;
        }
    }
    for (opt, mut selected) in &mut save_btns {
        let active = opt.0 == lobby.selected_save_idx;
        if selected.0 != active {
            selected.0 = active;
        }
    }

    for mut node in &mut host_sec_q {
        node.display = if lobby.active_tab == LobbyTab::Host {
            Display::Flex
        } else {
            Display::None
        };
    }
    for mut node in &mut join_sec_q {
        node.display = if lobby.active_tab == LobbyTab::Join {
            Display::Flex
        } else {
            Display::None
        };
    }
    for mut node in &mut new_planet_sec_q {
        node.display = if lobby.host_world_mode == HostWorldMode::NewPlanet {
            Display::Flex
        } else {
            Display::None
        };
    }
    for mut node in &mut saved_slot_sec_q {
        node.display = if lobby.host_world_mode == HostWorldMode::SavedSlot {
            Display::Flex
        } else {
            Display::None
        };
    }

    if let Some(entry) = lobby.selected_planet()
        && let Ok(mut text) = stats_q.single_mut()
    {
        **text = format_planet_stats(entry);
    }

    for (mut node, mut vis) in &mut err_banner_q {
        match &lobby.status_error {
            Some(_) => {
                node.display = Display::Flex;
                *vis = Visibility::Visible;
            }
            None => {
                node.display = Display::None;
                *vis = Visibility::Hidden;
            }
        }
    }
    for mut text in &mut err_text_q {
        match &lobby.status_error {
            Some(msg) => **text = format!("! {msg}"),
            None => text.clear(),
        }
    }
}

fn format_planet_stats(entry: &PlanetEntry) -> String {
    let p = &entry.profile;
    format!(
        "Planet: {} ({})\nGrid Size: {} x {} tiles\nIron Density: {}x\nSilicon Density: {}x\nSolar Efficiency: {}x\nStarting Capital: {} cr",
        p.name,
        entry.source_label,
        p.width,
        p.height,
        format_milli(p.iron_density_milli, false),
        format_milli(p.silicon_density_milli, false),
        format_milli(p.solar_efficiency_milli, false),
        format_milli(p.starting_credits_milli, false),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::state::app::StatesPlugin;
    use net_protocol::{DesyncLogRole, JsonlDesyncLogger};

    use crate::state::{SessionWorldSource, StatePlugin};

    fn sample_profile(id: &str, name: &str, seed: u64) -> PlanetProfile {
        PlanetProfile {
            id: id.to_owned(),
            name: name.to_owned(),
            seed,
            width: 32,
            height: 32,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        }
    }

    fn test_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "chokeprice_ui_test_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn new_game_discovers_planets_randomizes_seed_and_starts_solo_session() {
        let temp_root = test_temp_dir("new_game");
        let planets_dir = temp_root.join("planets");
        let mod_dir = temp_root.join("mod_planets");
        fs::create_dir_all(&planets_dir).expect("create temp planets dir");
        fs::create_dir_all(&mod_dir).expect("create temp mod planets dir");

        fs::write(
            planets_dir.join("mars_prototype.ron"),
            r#"(
                id: "mars_prototype",
                name: "Mars Prototype",
                seed: 3288334337,
                width: 64,
                height: 64,
                iron_density_milli: 1000,
                silicon_density_milli: 800,
                solar_efficiency_milli: 900,
                starting_credits_milli: 2000000,
            )"#,
        )
        .expect("write mars_prototype");
        fs::write(
            mod_dir.join("europa_rim.ron"),
            r#"(
                id: "europa_rim",
                name: "Europa Rim",
                seed: 777,
                width: 48,
                height: 48,
                iron_density_milli: 700,
                silicon_density_milli: 1200,
                solar_efficiency_milli: 450,
                starting_credits_milli: 3000000,
            )"#,
        )
        .expect("write mod planet");

        let fallback = sample_profile("fallback", "Fallback", 1);
        let discovered = discover_planets_with_mod_dirs(
            &temp_root,
            &[("europa_mod", mod_dir.clone())],
            &fallback,
        );
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].profile.id, "mars_prototype");
        assert_eq!(discovered[1].profile.id, "europa_rim");
        assert_eq!(discovered[1].source_label, "europa_mod");

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_root.clone()))
            .insert_resource(SavesRootDir(temp_root.join("saves")))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(fallback))
            .init_resource::<HudToast>()
            .init_resource::<crate::net::NetSessionState>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                crate::ui::MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();

        // Transition Home -> NewGame (1 frame dispatches action -> NextState, 2nd frame runs StateTransition).
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::NewGame));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::NewGame
        );

        // Randomize seed and verify the seed TextField updates to a new numeric string.
        app.world_mut().write_message(MenuAction::RandomizeSeed);
        app.update();

        let randomized_seed = app
            .world_mut()
            .query::<&TextField>()
            .single(app.world())
            .expect("seed field spawned")
            .value
            .clone();
        let parsed_seed: u64 = randomized_seed.parse().expect("randomized seed is numeric");

        // Start Solo game and verify ActiveSessionConfig & AppState::InGame transition.
        app.world_mut().write_message(MenuAction::StartSoloGame);
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let SessionWorldSource::PlanetProfile(ref launched_profile) =
            app.world().resource::<ActiveSessionConfig>().world_source
        else {
            panic!("expected PlanetProfile session source");
        };
        assert_eq!(launched_profile.id, "mars_prototype");
        assert_eq!(launched_profile.seed, parsed_seed);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn home_continue_disables_without_saves_and_loads_latest_save_when_present() {
        let temp_root = test_temp_dir("continue_save");
        let saves_dir = temp_root.join("saves");
        fs::create_dir_all(&saves_dir).expect("create saves dir");
        assert!(find_latest_valid_save(&saves_dir).is_none());

        let profile = sample_profile("mars_save", "Mars Save", 101);
        let mut world = sim_core::SimWorld::new(profile.clone());
        world.step();
        let older_bytes =
            sim_core::encode_save(&world, "Older Colony", 1_700_000_000, &[]).expect("older save");
        world.step();
        world.step();
        let newer_bytes =
            sim_core::encode_save(&world, "Newer Colony", 1_700_000_500, &[]).expect("newer save");

        fs::write(saves_dir.join("older.cpsave"), older_bytes).expect("write older save");
        fs::write(saves_dir.join("newer.cpsave"), newer_bytes).expect("write newer save");
        fs::write(saves_dir.join("corrupt.cpsave"), b"BAD_MAGIC").expect("write corrupt save");

        let (_path, latest) = find_latest_valid_save(&saves_dir).expect("finds newest valid save");
        assert_eq!(latest.save_name, "Newer Colony");
        assert_eq!(latest.tick.0, 3);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_root.clone()))
            .insert_resource(SavesRootDir(saves_dir))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(profile))
            .init_resource::<HudToast>()
            .init_resource::<crate::net::NetSessionState>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                crate::ui::MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();

        // About screen opens and spawns AboutMenuRoot.
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::About));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::About
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<AboutMenuRoot>>()
                .iter(app.world())
                .count(),
            1
        );

        // ContinueLatestSave loads newest save into PreloadedWorld and enters InGame.
        app.world_mut()
            .write_message(MenuAction::ContinueLatestSave);
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let SessionWorldSource::PreloadedWorld(ref loaded) =
            app.world().resource::<ActiveSessionConfig>().world_source
        else {
            panic!("expected PreloadedWorld session source");
        };
        assert_eq!(loaded.tick().0, 3);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn home_continue_corrupt_newest_shows_banner_and_stays_in_menu() {
        let temp_root = test_temp_dir("corrupt_continue");
        let saves_dir = temp_root.join("saves");
        fs::create_dir_all(&saves_dir).expect("create saves dir");

        let profile = sample_profile("mars_corrupt", "Mars Corrupt", 101);
        let mut world = sim_core::SimWorld::new(profile.clone());
        world.step();
        let mut bytes =
            sim_core::encode_save(&world, "Damaged Colony", 1_700_000_999, &[]).expect("encode");
        let last = bytes.last_mut().expect("non-empty");
        *last ^= 0xFF;
        fs::write(saves_dir.join("damaged.cpsave"), &bytes).expect("write damaged save");

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_root.clone()))
            .insert_resource(SavesRootDir(saves_dir))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(profile))
            .init_resource::<HudToast>()
            .init_resource::<crate::net::NetSessionState>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                crate::ui::MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();

        app.world_mut()
            .write_message(MenuAction::ContinueLatestSave);
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        let toast = app.world().resource::<HudToast>();
        assert!(toast.message.is_some());
        assert_eq!(toast.kind, crate::sim::ToastKind::Error);

        let banner_vis = app
            .world_mut()
            .query_filtered::<&Visibility, With<crate::ui::MenuToastBanner>>()
            .single(app.world())
            .expect("MenuToastBanner exists on Home");
        assert_eq!(*banner_vis, Visibility::Visible);

        let _ = fs::remove_dir_all(&temp_root);
    }

    fn build_lobby_test_app(temp_root: &Path, settings: UserSettings) -> App {
        let saves_dir = temp_root.join("saves");
        let config_dir = temp_root.join("config");
        let mods_dir = temp_root.join("mods");
        let fallback = sample_profile("mars_lobby", "Mars Lobby", 42);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_root.to_path_buf()))
            .insert_resource(SavesRootDir(saves_dir.clone()))
            .insert_resource(UserDirs {
                config_dir,
                saves_dir,
                mods_dir,
            })
            .insert_resource(settings)
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(fallback))
            .init_resource::<HudToast>()
            .init_resource::<crate::net::NetSessionState>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                crate::ui::MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    #[test]
    fn lobby_prefills_from_settings_and_persists_on_host_launch() {
        let temp_root = test_temp_dir("lobby_host_prefill");
        let planets_dir = temp_root.join("planets");
        fs::create_dir_all(&planets_dir).expect("create planets dir");
        fs::write(
            planets_dir.join("mars_lobby.ron"),
            r#"(
                id: "mars_lobby",
                name: "Mars Lobby",
                seed: 12345,
                width: 32,
                height: 32,
                iron_density_milli: 1000,
                silicon_density_milli: 800,
                solar_efficiency_milli: 900,
                starting_credits_milli: 2000000,
            )"#,
        )
        .expect("write planet");

        let mut settings = UserSettings::default();
        settings.multiplayer.player_name = "SavedLead".to_owned();
        settings.multiplayer.default_port = 6102;
        settings.multiplayer.last_join_addr = "10.0.0.4:6102".to_owned();

        let mut app = build_lobby_test_app(&temp_root, settings);
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Multiplayer));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Multiplayer
        );
        {
            let draft = app.world().resource::<LobbyDraft>();
            assert_eq!(draft.player_name, "SavedLead");
            assert_eq!(draft.host_port, "6102");
            assert_eq!(draft.join_addr, "10.0.0.4:6102");
        }

        // Probe a free ephemeral port and type a new callsign + port into TextFields.
        let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("probe available UDP port");
        let free_port = probe.local_addr().expect("probe addr").port();
        drop(probe);

        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_NAME_FIELD_ID {
                field.value = "HostCaptain".to_owned();
            } else if field.id == LOBBY_HOST_PORT_FIELD_ID {
                field.value = free_port.to_string();
            }
        }
        app.update();

        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartHost));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        assert_eq!(
            app.world().resource::<ActiveSessionConfig>().mode,
            SessionMode::Host {
                bind_addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, free_port)),
                name: "HostCaptain".to_owned(),
            }
        );

        let user_dirs = app.world().resource::<UserDirs>().clone();
        let reloaded = UserSettings::load_or_default(&user_dirs.settings_file());
        assert_eq!(reloaded.multiplayer.player_name, "HostCaptain");
        assert_eq!(reloaded.multiplayer.default_port, free_port);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn lobby_host_rejects_invalid_port_occupied_port_and_corrupt_save() {
        let temp_root = test_temp_dir("lobby_host_errors");
        let saves_dir = temp_root.join("saves");
        fs::create_dir_all(&saves_dir).expect("create saves dir");

        let profile = sample_profile("mars_err", "Mars Err", 7);
        let mut world = sim_core::SimWorld::new(profile);
        world.step();
        let mut bytes =
            sim_core::encode_save(&world, "Bad Payload", 1_700_000_100, &[]).expect("encode");
        let last = bytes.last_mut().expect("non-empty");
        *last ^= 0xFF;
        fs::write(saves_dir.join("bad_slot.cpsave"), &bytes).expect("write corrupt save");

        let mut app = build_lobby_test_app(&temp_root, UserSettings::default());
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Multiplayer));
        app.update();
        app.update();

        // 1. Port = 0 rejected.
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_HOST_PORT_FIELD_ID {
                field.value = "0".to_owned();
            }
        }
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartHost));
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert!(
            app.world()
                .resource::<LobbyDraft>()
                .status_error
                .as_deref()
                .is_some_and(|e| e.contains("port"))
        );

        // 2. Occupied UDP port rejected cleanly without panicking.
        let occupied = std::net::UdpSocket::bind("0.0.0.0:0").expect("bind occupied socket");
        let occupied_port = occupied.local_addr().expect("occupied addr").port();
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_HOST_PORT_FIELD_ID {
                field.value = occupied_port.to_string();
            }
        }
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartHost));
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert!(
            app.world()
                .resource::<LobbyDraft>()
                .status_error
                .as_deref()
                .is_some_and(|e| e.contains("unavailable"))
        );
        drop(occupied);

        // 3. Corrupt .cpsave in SavedSlot mode rejected cleanly.
        let free = std::net::UdpSocket::bind("0.0.0.0:0").expect("bind free");
        let free_port = free.local_addr().expect("free addr").port();
        drop(free);
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_HOST_PORT_FIELD_ID {
                field.value = free_port.to_string();
            }
        }
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::SelectHostWorldMode(
                HostWorldMode::SavedSlot,
            )));
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartHost));
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert!(
            app.world()
                .resource::<LobbyDraft>()
                .status_error
                .as_deref()
                .is_some_and(|e| e.contains("Failed to load"))
        );

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn lobby_host_launches_saved_cpsave_world_into_authoritative_server() {
        let temp_root = test_temp_dir("lobby_host_save");
        let saves_dir = temp_root.join("saves");
        fs::create_dir_all(&saves_dir).expect("create saves dir");

        let profile = sample_profile("mars_saved_host", "Mars Saved Host", 99);
        let mut world = sim_core::SimWorld::new(profile);
        for _ in 0..7 {
            world.step();
        }
        let expected_hash = world.state_hash();
        let bytes = sim_core::encode_save(&world, "Coop Base", 1_700_000_700, &[]).expect("encode");
        fs::write(saves_dir.join("coop_base.cpsave"), bytes).expect("write save");

        let mut app = build_lobby_test_app(&temp_root, UserSettings::default());
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Multiplayer));
        app.update();
        app.update();

        let free = std::net::UdpSocket::bind("0.0.0.0:0").expect("bind free");
        let free_port = free.local_addr().expect("free addr").port();
        drop(free);
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_HOST_PORT_FIELD_ID {
                field.value = free_port.to_string();
            }
        }
        app.update();

        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::SelectHostWorldMode(
                HostWorldMode::SavedSlot,
            )));
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::SelectHostSave(0)));
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartHost));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let cfg = app.world().resource::<ActiveSessionConfig>();
        assert!(matches!(cfg.mode, SessionMode::Host { .. }));
        let SessionWorldSource::PreloadedWorld(ref preloaded) = cfg.world_source else {
            panic!("expected PreloadedWorld from SavedSlot host launch");
        };
        assert_eq!(preloaded.tick().0, 7);
        assert_eq!(preloaded.state_hash(), expected_hash);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn lobby_join_validates_addr_persists_settings_and_enters_connecting() {
        let temp_root = test_temp_dir("lobby_join_ok");
        let mut app = build_lobby_test_app(&temp_root, UserSettings::default());
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Multiplayer));
        app.update();
        app.update();

        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::SelectTab(
                LobbyTab::Join,
            )));
        app.update();

        // Malformed address must keep user on MenuScreen::Multiplayer with error banner.
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_JOIN_ADDR_FIELD_ID {
                field.value = "bad_host_without_port".to_owned();
            }
        }
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartJoin));
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert!(app.world().resource::<LobbyDraft>().status_error.is_some());

        // Valid address persists settings and transitions to AppState::Connecting.
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == LOBBY_NAME_FIELD_ID {
                field.value = "RemoteMiner".to_owned();
            } else if field.id == LOBBY_JOIN_ADDR_FIELD_ID {
                field.value = "127.0.0.1:5432".to_owned();
            }
        }
        app.update();
        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::StartJoin));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::Connecting
        );
        assert_eq!(
            app.world().resource::<ActiveSessionConfig>().mode,
            SessionMode::Join {
                server_addr: "127.0.0.1:5432".parse().expect("valid addr"),
                name: "RemoteMiner".to_owned(),
                client_id: match app.world().resource::<ActiveSessionConfig>().mode {
                    SessionMode::Join { client_id, .. } => client_id,
                    _ => 0,
                },
            }
        );

        let user_dirs = app.world().resource::<UserDirs>().clone();
        let reloaded = UserSettings::load_or_default(&user_dirs.settings_file());
        assert_eq!(reloaded.multiplayer.player_name, "RemoteMiner");
        assert_eq!(reloaded.multiplayer.last_join_addr, "127.0.0.1:5432");

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn mods_screen_lists_valid_and_broken_mods_prevents_enabling_invalid() {
        let temp_root = test_temp_dir("mods_invalid_ui");
        let mods_dir = temp_root.join("mods");
        fs::create_dir_all(mods_dir.join("good_mod")).expect("good_mod dir");
        fs::write(
            mods_dir.join("good_mod/mod.ron"),
            r#"(
                id: "good_mod",
                name: "Good Mod",
                version: "1.0.0",
                author: "Apsmark",
                description: "Clean pack.",
            )"#,
        )
        .expect("good mod.ron");
        fs::create_dir_all(mods_dir.join("bad_ron")).expect("bad_ron dir");
        fs::write(mods_dir.join("bad_ron/mod.ron"), "((( broken").expect("bad mod.ron");
        fs::create_dir_all(mods_dir.join("missing_dep")).expect("missing_dep dir");
        fs::write(
            mods_dir.join("missing_dep/mod.ron"),
            r#"(
                id: "missing_dep",
                name: "Missing Dep",
                version: "1.0.0",
                dependencies: ["nonexistent_mod"],
            )"#,
        )
        .expect("missing_dep mod.ron");

        let mut app = build_lobby_test_app(&temp_root, UserSettings::default());
        app.insert_resource(ModsRootDir(mods_dir));
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Mods));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Mods
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<ModsMenuRoot>>()
                .iter(app.world())
                .count(),
            1
        );

        let draft = app.world().resource::<ModsDraft>();
        assert_eq!(draft.entries.len(), 3);
        assert!(
            draft
                .entries
                .iter()
                .any(|e| e.id == "good_mod" && e.status.is_valid())
        );
        assert!(
            draft
                .entries
                .iter()
                .any(|e| e.id == "missing_dep" && !e.status.is_valid())
        );
        assert!(
            draft
                .entries
                .iter()
                .any(|e| e.folder_name == "bad_ron" && !e.status.is_valid())
        );

        // Attempting to toggle an invalid mod is rejected without enabling it.
        app.world_mut()
            .write_message(MenuAction::Mods(ModsMenuAction::ToggleMod(
                "missing_dep".to_owned(),
            )));
        app.update();

        let draft = app.world().resource::<ModsDraft>();
        let missing_entry = draft
            .entries
            .iter()
            .find(|e| e.id == "missing_dep")
            .expect("missing_dep row");
        assert!(!missing_entry.enabled);
        assert!(
            draft
                .status_message
                .as_ref()
                .is_some_and(|(msg, is_err)| *is_err && msg.contains("Cannot enable"))
        );

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn mods_screen_reorders_toggles_applies_theme_and_updates_hash() {
        let temp_root = test_temp_dir("mods_apply_ui");
        let mods_dir = temp_root.join("mods");
        let planets_dir = temp_root.join("planets");
        fs::create_dir_all(&planets_dir).expect("core planets dir");
        fs::write(
            planets_dir.join("mars_prototype.ron"),
            r#"(
                id: "mars_prototype",
                name: "Mars Core",
                seed: 10,
                width: 32,
                height: 32,
                iron_density_milli: 1000,
                silicon_density_milli: 800,
                solar_efficiency_milli: 900,
                starting_credits_milli: 2000000,
            )"#,
        )
        .expect("core planet");

        let mod_a = mods_dir.join("alpha_pack");
        fs::create_dir_all(mod_a.join("planets")).expect("alpha planets");
        fs::create_dir_all(mod_a.join("ui")).expect("alpha ui");
        fs::write(
            mod_a.join("mod.ron"),
            r#"(id: "alpha_pack", name: "Alpha Pack", version: "1.0.0", author: "Dev")"#,
        )
        .expect("alpha mod.ron");
        fs::write(
            mod_a.join("economy.ron"),
            "(cost_conduit_milli: 2_000, alloy_price_milli: 25_000)",
        )
        .expect("alpha economy.ron");
        fs::write(mod_a.join("ui/theme.ron"), "(corner_radius_px: 11.0)").expect("alpha theme.ron");
        fs::write(
            mod_a.join("planets/titan_mod.ron"),
            r#"(
                id: "titan_mod",
                name: "Titan Colony",
                seed: 555,
                width: 32,
                height: 32,
                iron_density_milli: 900,
                silicon_density_milli: 1100,
                solar_efficiency_milli: 400,
                starting_credits_milli: 2500000,
            )"#,
        )
        .expect("titan planet");

        let mod_b = mods_dir.join("beta_pack");
        fs::create_dir_all(mod_b.join("ui")).expect("beta ui");
        fs::write(
            mod_b.join("mod.ron"),
            r#"(id: "beta_pack", name: "Beta Pack", version: "0.2.0")"#,
        )
        .expect("beta mod.ron");
        fs::write(mod_b.join("economy.ron"), "(alloy_price_milli: 40_000)")
            .expect("beta economy.ron");
        fs::write(mod_b.join("ui/theme.ron"), "(corner_radius_px: 4.0)").expect("beta theme.ron");

        let mut app = build_lobby_test_app(&temp_root, UserSettings::default());
        app.insert_resource(ModsRootDir(mods_dir));
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Mods));
        app.update();
        app.update();

        // Enable both mods and move beta_pack above alpha_pack.
        app.world_mut()
            .write_message(MenuAction::Mods(ModsMenuAction::ToggleMod(
                "alpha_pack".to_owned(),
            )));
        app.world_mut()
            .write_message(MenuAction::Mods(ModsMenuAction::ToggleMod(
                "beta_pack".to_owned(),
            )));
        app.world_mut()
            .write_message(MenuAction::Mods(ModsMenuAction::MoveUp(
                "beta_pack".to_owned(),
            )));
        app.update();

        // Apply mods: persists mods_enabled.ron, layers economy + theme, updates hash.
        app.world_mut()
            .write_message(MenuAction::Mods(ModsMenuAction::Apply));
        app.update();
        app.update();

        let registry = app.world().resource::<ModRegistry>();
        assert_eq!(registry.enabled_order(), &["beta_pack", "alpha_pack"]);
        assert_ne!(registry.mod_set_hash(), sim_core::vanilla_mod_set_hash());
        assert_eq!(registry.merged_ruleset().cost_conduit_milli, 2_000);
        // alpha_pack is second in load order so its alloy_price_milli (25_000) & corner_radius_px (11.0) win.
        assert_eq!(registry.merged_ruleset().alloy_price_milli, 25_000);
        assert!((app.world().resource::<UiTheme>().corner_radius_px - 11.0).abs() < f32::EPSILON);

        let user_dirs = app.world().resource::<UserDirs>().clone();
        let (persisted, warning) =
            crate::mods::EnabledModsConfig::load_or_default(&user_dirs.mods_enabled_file());
        assert!(warning.is_none());
        assert_eq!(persisted.enabled, vec!["beta_pack", "alpha_pack"]);

        // Entering NewGame discovers the enabled mod's planet and launches with merged ruleset.
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::NewGame));
        app.update();
        app.update();

        let new_game = app.world().resource::<NewGameState>();
        assert_eq!(new_game.planets.len(), 2);
        assert!(new_game.planets.iter().any(|p| p.profile.id == "titan_mod"));

        app.world_mut().write_message(MenuAction::StartSoloGame);
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let cfg = app.world().resource::<ActiveSessionConfig>();
        assert_eq!(cfg.ruleset.cost_conduit_milli, 2_000);
        assert_eq!(cfg.ruleset.alloy_price_milli, 25_000);
        assert_ne!(cfg.required_mod_set_hash, sim_core::vanilla_mod_set_hash());

        let _ = fs::remove_dir_all(&temp_root);
    }
}
