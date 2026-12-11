// SPDX-License-Identifier: MPL-2.0
//! Data-driven Main Menu (`Home`, `NewGame`, `About`, and navigable sub-screen views).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::app::AppExit;
use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;
use sim_core::PlanetProfile;

use crate::hud::format_milli;
use crate::net::{NetShutdownQueries, SessionMode, shutdown_active_network_session};
use crate::paths::UserDirs;
use crate::save_io::SaveCatalog;
use crate::sim::HudToast;
use crate::state::{ActiveSessionConfig, AppState, MenuScreen, PlayState};
use crate::ui::pause_menu::PauseSubPanel;
use crate::ui::save_browser::refresh_catalog_from_env;
use crate::ui::widgets::{
    ButtonSelected, FocusedField, InputFilter, TextField, TextFieldValueText, UiEscIntercepted,
    menu_button_bundle, panel_frame_bundle, screen_backdrop_bundle, text_field_bundle,
};
use crate::ui::{
    AssetsRootDir, MenuAction, MenuLayout, SavesRootDir, UiKeyboardSet, UiSyncSet, UiSystemSet,
    UiTheme, UnavailableBehavior, menu_toast_banner_bundle,
};

const SEED_FIELD_ID: &str = "new_game_seed";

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

/// Root marker for navigable Phase 4–6 placeholder screens when enabled in `menus.ron`.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PlaceholderScreenRoot;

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
    new_game: ResMut<'w, NewGameState>,
    pause_sub_panel: ResMut<'w, PauseSubPanel>,
    focused: ResMut<'w, FocusedField>,
    toast: ResMut<'w, HudToast>,
    fields: Query<'w, 's, &'static mut TextField>,
    app_exit: MessageWriter<'w, AppExit>,
}

/// Register Main Menu lifecycle systems, `Esc` navigation, and centralized action dispatch.
pub(crate) fn register_main_menu_plugin(app: &mut App) {
    app.register_type::<MainMenuRoot>()
        .register_type::<NewGameMenuRoot>()
        .register_type::<AboutMenuRoot>()
        .register_type::<PlaceholderScreenRoot>()
        .register_type::<PlanetListOption>()
        .register_type::<PlanetStatsText>()
        .register_type::<SeedValidationText>()
        .init_resource::<NewGameState>()
        .add_systems(OnEnter(MenuScreen::Home), spawn_home_menu)
        .add_systems(OnEnter(MenuScreen::NewGame), spawn_new_game_menu)
        .add_systems(OnExit(MenuScreen::NewGame), clear_menu_focus)
        .add_systems(OnEnter(MenuScreen::About), spawn_about_menu)
        .add_systems(OnEnter(MenuScreen::Multiplayer), spawn_placeholder_screen)
        .add_systems(OnEnter(MenuScreen::Mods), spawn_placeholder_screen)
        .add_systems(OnExit(AppState::MainMenu), clear_menu_focus)
        .add_systems(
            Update,
            handle_main_menu_escape
                .in_set(UiKeyboardSet::EscapeHandlers)
                .run_if(in_state(AppState::MainMenu)),
        )
        .add_systems(
            Update,
            dispatch_menu_actions
                .in_set(UiSystemSet::DispatchActions)
                .run_if(on_message::<MenuAction>),
        )
        .add_systems(
            Update,
            sync_new_game_visuals
                .in_set(UiSyncSet::DomainState)
                .run_if(in_state(MenuScreen::NewGame)),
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
    mut catalog: ResMut<SaveCatalog>,
    toast: Res<HudToast>,
) {
    refresh_catalog_from_env(saves_root.as_deref(), user_dirs.as_deref(), &mut catalog);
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
    mut new_game: ResMut<NewGameState>,
) {
    new_game.planets =
        discover_planets_with_mod_dirs(&assets_dir.0, &[], &session_config.default_profile);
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

fn spawn_placeholder_screen(
    mut commands: Commands,
    screen: Res<State<MenuScreen>>,
    theme: Res<UiTheme>,
) {
    let active = *screen.get();
    let (heading, summary) = match active {
        MenuScreen::Multiplayer => (
            "MULTIPLAYER",
            "Host / Join co-op lobby UI arrives in Phase 5.",
        ),
        MenuScreen::Mods => (
            "MOD MANAGER",
            "RON mod load-order and mod_set_hash browser arrive in Phase 6.",
        ),
        MenuScreen::Home
        | MenuScreen::NewGame
        | MenuScreen::LoadGame
        | MenuScreen::Settings
        | MenuScreen::About => return,
    };

    commands
        .spawn((
            screen_backdrop_bundle("PlaceholderScreenRoot", &theme, false, None),
            PlaceholderScreenRoot,
            DespawnOnExit(active),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle("PlaceholderPanel", &theme, 500.0, 14.0))
                .with_children(|panel| {
                    panel.spawn((
                        Text::new(heading),
                        theme.text_font(theme.font_size_heading_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn((
                        Text::new(summary),
                        theme.text_font(theme.font_size_body_px),
                        TextColor(theme.text_secondary.to_color()),
                        Pickable::IGNORE,
                    ));
                    panel.spawn(menu_button_bundle(
                        "PlaceholderBackBtn".to_owned(),
                        "Back",
                        Some("ESC"),
                        MenuAction::OpenScreen(MenuScreen::Home),
                        false,
                        false,
                        px(160.0),
                        &theme,
                    ));
                });
        });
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
            MenuAction::ContinueLatestSave | MenuAction::Saves(_) | MenuAction::Settings(_) => {}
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
    *ctx.session_config = ActiveSessionConfig::solo_profile(profile);
    ctx.next_app_state.set_if_different(AppState::InGame);
}

fn set_seed_field(fields: &mut Query<'_, '_, &'static mut TextField>, value: &str) {
    for mut field in fields.iter_mut() {
        if field.id == SEED_FIELD_ID {
            field.value = value.to_owned();
        }
    }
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
}
