// SPDX-License-Identifier: MPL-2.0
//! Main Menu Load Game browser and Pause Menu Save/Load sub-panels.

use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;
use server_headless::AuthoritativeSimWorld;

use crate::hud::format_milli;
use crate::mods::ModRegistry;
use crate::net::{NetSessionState, SessionMode};
use crate::paths::UserDirs;
use crate::save_io::{
    SaveCatalog, SaveSlotEntry, SlotName, WorldReloaded, delete_slot, format_utc_timestamp,
    load_slot, now_unix_secs, resolve_active_saves_dir, save_world_to_slot, scan_saves_dir,
};
use crate::sim::{HudToast, LocalSimWorld, PendingCommands};
use crate::state::{ActiveSessionConfig, AppState, MenuScreen, PlayState};
use crate::ui::pause_menu::{PauseSubPanel, PauseSubPanelRoot};
use crate::ui::widgets::{
    ButtonSelected, FocusedField, InputFilter, MenuButton, TextField, menu_button_bundle,
    panel_frame_bundle, screen_backdrop_bundle, text_field_bundle,
};
use crate::ui::{
    MenuAction, SaveMenuAction, SavesRootDir, UiSyncSet, UiSystemSet, UiTheme,
    menu_toast_banner_bundle,
};

pub const SAVE_SLOT_FIELD_ID: &str = "save_slot_name";

/// Root marker for the Main Menu Load Game browser screen.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct LoadGameMenuRoot;

/// Root marker for the Pause Menu Save Game sub-panel.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PauseSavePanelRoot;

/// Root marker for the Pause Menu Load Game sub-panel.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PauseLoadPanelRoot;

/// Container holding dynamically refreshed save rows.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct SaveListContainer {
    pub mode: SaveListMode,
}

/// Rendering mode for [`SaveListContainer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum SaveListMode {
    #[default]
    LoadBrowser,
    PauseSavePicker,
}

/// Marker on the primary Save button in Pause Save panel so overwrite confirmation updates it.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct SaveCommitButton;

/// Inline status text inside Save/Load panels.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct SavePanelStatusText;

/// Transient state for two-click Delete / Overwrite confirmation and inline feedback.
#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub struct SaveBrowserState {
    pub pending_delete_slot: Option<String>,
    pub pending_overwrite_slot: Option<String>,
    pub status_message: Option<(String, bool)>,
}

#[derive(SystemParam)]
pub(crate) struct SaveDispatchCtx<'w, 's> {
    app_state: Res<'w, State<AppState>>,
    next_app_state: ResMut<'w, NextState<AppState>>,
    next_play_state: Option<ResMut<'w, NextState<PlayState>>>,
    session_config: ResMut<'w, ActiveSessionConfig>,
    saves_root: Option<Res<'w, SavesRootDir>>,
    user_dirs: Option<Res<'w, UserDirs>>,
    mods: Option<Res<'w, ModRegistry>>,
    catalog: ResMut<'w, SaveCatalog>,
    browser_state: ResMut<'w, SaveBrowserState>,
    pause_sub_panel: ResMut<'w, PauseSubPanel>,
    focused: ResMut<'w, FocusedField>,
    toast: ResMut<'w, HudToast>,
    local_sim: Option<ResMut<'w, LocalSimWorld>>,
    auth_sim: Option<Res<'w, AuthoritativeSimWorld>>,
    net_session: Option<Res<'w, NetSessionState>>,
    pending_commands: Option<ResMut<'w, PendingCommands>>,
    world_reloaded: MessageWriter<'w, WorldReloaded>,
    fields: Query<'w, 's, &'static mut TextField>,
}

/// Register Load Game screen, Save/Load action dispatcher, and reactive list sync.
pub(crate) fn register_save_browser_plugin(app: &mut App) {
    app.register_type::<LoadGameMenuRoot>()
        .register_type::<PauseSavePanelRoot>()
        .register_type::<PauseLoadPanelRoot>()
        .register_type::<SaveListContainer>()
        .register_type::<SaveListMode>()
        .register_type::<SaveCommitButton>()
        .register_type::<SavePanelStatusText>()
        .init_resource::<SaveBrowserState>()
        .add_systems(OnEnter(MenuScreen::LoadGame), spawn_load_game_screen)
        .add_systems(OnExit(MenuScreen::LoadGame), reset_browser_state)
        .add_systems(OnExit(PlayState::Paused), reset_browser_state)
        .add_systems(
            Update,
            dispatch_save_actions
                .in_set(UiSystemSet::DispatchActions)
                .run_if(on_message::<MenuAction>),
        )
        .add_systems(
            Update,
            (
                sync_save_list_containers,
                sync_save_commit_button,
                sync_save_status_text,
            )
                .in_set(UiSyncSet::DomainState),
        );
}

fn reset_browser_state(mut state: ResMut<SaveBrowserState>, mut focused: ResMut<FocusedField>) {
    *state = SaveBrowserState::default();
    if focused.0 == Some(SAVE_SLOT_FIELD_ID) {
        focused.0 = None;
    }
}

pub(crate) fn refresh_catalog_from_env(
    saves_root: Option<&SavesRootDir>,
    user_dirs: Option<&UserDirs>,
    mods: Option<&ModRegistry>,
    catalog: &mut SaveCatalog,
) {
    let local_mods = mods.map_or(&[][..], ModRegistry::active_stamps);
    if let Some(dir) = resolve_active_saves_dir(saves_root, user_dirs) {
        *catalog = scan_saves_dir(&dir, local_mods);
    } else {
        *catalog = SaveCatalog::default();
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_load_game_screen(
    mut commands: Commands,
    theme: Res<UiTheme>,
    saves_root: Option<Res<SavesRootDir>>,
    user_dirs: Option<Res<UserDirs>>,
    mods: Option<Res<ModRegistry>>,
    mut catalog: ResMut<SaveCatalog>,
    mut browser_state: ResMut<SaveBrowserState>,
    toast: Res<HudToast>,
) {
    refresh_catalog_from_env(
        saves_root.as_deref(),
        user_dirs.as_deref(),
        mods.as_deref(),
        &mut catalog,
    );
    *browser_state = SaveBrowserState::default();

    commands
        .spawn((
            screen_backdrop_bundle("LoadGameMenuRoot", &theme, false, None),
            LoadGameMenuRoot,
            DespawnOnExit(MenuScreen::LoadGame),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "LoadGamePanel",
                &theme,
                760.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("LoadGameHeading"),
                    Text::new("LOAD GAME"),
                    theme.text_font(theme.font_size_heading_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn(menu_toast_banner_bundle(&theme, &toast));
                panel.spawn((
                    Name::new("LoadGameStatusText"),
                    SavePanelStatusText,
                    Visibility::Hidden,
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(String::new()),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(theme.accent_amber.to_color()),
                    Pickable::IGNORE,
                ));
                panel
                    .spawn((
                        Name::new("LoadGameListContainer"),
                        SaveListContainer {
                            mode: SaveListMode::LoadBrowser,
                        },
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
                        populate_save_list_children(
                            list,
                            &catalog,
                            &browser_state,
                            SaveListMode::LoadBrowser,
                            &theme,
                        );
                    });
                panel.spawn(menu_button_bundle(
                    "LoadGameBackBtn".to_owned(),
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

/// Spawn the Pause Menu Save Game sub-panel (`PauseSubPanel::SaveGame`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_pause_save_panel(
    commands: &mut Commands,
    theme: &UiTheme,
    catalog: &SaveCatalog,
    browser_state: &SaveBrowserState,
    local_sim: Option<&LocalSimWorld>,
    auth_sim: Option<&AuthoritativeSimWorld>,
    session: Option<&NetSessionState>,
) {
    let default_slot = default_save_slot_name(local_sim, auth_sim, session);

    commands
        .spawn((
            screen_backdrop_bundle("PauseSavePanelRoot", theme, true, Some(21)),
            PauseSubPanelRoot,
            PauseSavePanelRoot,
            DespawnOnExit(PlayState::Paused),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "PauseSavePanel",
                theme,
                680.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("PauseSaveHeading"),
                    Text::new("SAVE GAME"),
                    theme.text_font(theme.font_size_heading_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("PauseSaveSlotLabel"),
                    Text::new("Slot Name (letters, digits, spaces, _ or -):"),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(theme.text_secondary.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Node {
                        width: percent(100),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(10.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                    children![
                        text_field_bundle(
                            "PauseSaveSlotField",
                            TextField {
                                id: SAVE_SLOT_FIELD_ID,
                                value: default_slot,
                                placeholder: "colony_name".to_owned(),
                                max_len: 32,
                                filter: InputFilter::AsciiIdent,
                            },
                            420.0,
                            theme,
                        ),
                        (
                            SaveCommitButton,
                            menu_button_bundle(
                                "PauseSaveCommitBtn".to_owned(),
                                "Save Slot",
                                None,
                                MenuAction::Saves(SaveMenuAction::SaveFromField),
                                false,
                                false,
                                px(200.0),
                                theme,
                            ),
                        ),
                    ],
                ));
                panel.spawn((
                    Name::new("PauseSaveStatusText"),
                    SavePanelStatusText,
                    Visibility::Hidden,
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(String::new()),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(theme.accent_amber.to_color()),
                    Pickable::IGNORE,
                ));
                panel
                    .spawn((
                        Name::new("PauseSaveExistingList"),
                        SaveListContainer {
                            mode: SaveListMode::PauseSavePicker,
                        },
                        Node {
                            width: percent(100),
                            max_height: px(250.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(6.0),
                            overflow: Overflow::scroll_y(),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|list| {
                        populate_save_list_children(
                            list,
                            catalog,
                            browser_state,
                            SaveListMode::PauseSavePicker,
                            theme,
                        );
                    });
                panel.spawn(menu_button_bundle(
                    "PauseSaveBackBtn".to_owned(),
                    "Back",
                    Some("ESC"),
                    MenuAction::ClosePauseSubPanel,
                    false,
                    false,
                    px(160.0),
                    theme,
                ));
            });
        });
}

/// Spawn the Pause Menu Load Game sub-panel (`PauseSubPanel::LoadGame`, Solo only).
pub(crate) fn spawn_pause_load_panel(
    commands: &mut Commands,
    theme: &UiTheme,
    catalog: &SaveCatalog,
    browser_state: &SaveBrowserState,
) {
    commands
        .spawn((
            screen_backdrop_bundle("PauseLoadPanelRoot", theme, true, Some(21)),
            PauseSubPanelRoot,
            PauseLoadPanelRoot,
            DespawnOnExit(PlayState::Paused),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "PauseLoadPanel",
                theme,
                760.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("PauseLoadHeading"),
                    Text::new("LOAD GAME (SOLO)"),
                    theme.text_font(theme.font_size_heading_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("PauseLoadStatusText"),
                    SavePanelStatusText,
                    Visibility::Hidden,
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(String::new()),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(theme.accent_amber.to_color()),
                    Pickable::IGNORE,
                ));
                panel
                    .spawn((
                        Name::new("PauseLoadListContainer"),
                        SaveListContainer {
                            mode: SaveListMode::LoadBrowser,
                        },
                        Node {
                            width: percent(100),
                            max_height: px(320.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(8.0),
                            overflow: Overflow::scroll_y(),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|list| {
                        populate_save_list_children(
                            list,
                            catalog,
                            browser_state,
                            SaveListMode::LoadBrowser,
                            theme,
                        );
                    });
                panel.spawn(menu_button_bundle(
                    "PauseLoadBackBtn".to_owned(),
                    "Back",
                    Some("ESC"),
                    MenuAction::ClosePauseSubPanel,
                    false,
                    false,
                    px(160.0),
                    theme,
                ));
            });
        });
}

fn default_save_slot_name(
    local_sim: Option<&LocalSimWorld>,
    auth_sim: Option<&AuthoritativeSimWorld>,
    session: Option<&NetSessionState>,
) -> String {
    let world = match session.map(|s| &s.mode) {
        Some(SessionMode::Host { .. }) => auth_sim.map(AuthoritativeSimWorld::world),
        _ => local_sim.map(LocalSimWorld::world),
    };
    let Some(world) = world else {
        return "colony_save".to_owned();
    };
    let raw = format!("{}_t{}", world.profile().id, world.tick().0);
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        .take(32)
        .collect()
}

fn populate_save_list_children(
    list: &mut ChildSpawnerCommands,
    catalog: &SaveCatalog,
    browser_state: &SaveBrowserState,
    mode: SaveListMode,
    theme: &UiTheme,
) {
    if catalog.entries.is_empty() {
        list.spawn((
            Text::new("No valid .cpsave files found."),
            theme.text_font(theme.font_size_body_px),
            TextColor(theme.text_muted.to_color()),
            Pickable::IGNORE,
        ));
    } else {
        for entry in &catalog.entries {
            match mode {
                SaveListMode::LoadBrowser => {
                    spawn_load_slot_row(list, entry, browser_state, theme);
                }
                SaveListMode::PauseSavePicker => {
                    let meta = format!(
                        "{}  |  Tick {}  |  {} cr  |  {} bldgs  |  {}",
                        entry.header.planet_name,
                        entry.header.tick.0,
                        format_milli(entry.header.credits_milli, false),
                        entry.header.building_count,
                        format_utc_timestamp(entry.header.saved_unix_secs),
                    );
                    list.spawn(menu_button_bundle(
                        format!("SavePick_{}", entry.slot),
                        format!("{}  |  {meta}", entry.header.save_name),
                        Some("PICK"),
                        MenuAction::Saves(SaveMenuAction::PickSlotForSave(
                            entry.slot.as_str().to_owned(),
                        )),
                        false,
                        false,
                        percent(100),
                        theme,
                    ));
                }
            }
        }
    }

    if !catalog.invalid.is_empty() {
        let count = catalog.invalid.len();
        let noun = if count == 1 { "file" } else { "files" };
        list.spawn((
            Name::new("SkippedCorruptSavesNotice"),
            Text::new(format!(
                "{count} unreadable/corrupt .cpsave {noun} skipped during scan."
            )),
            theme.text_font(theme.font_size_small_px),
            TextColor(theme.accent_amber.to_color()),
            Pickable::IGNORE,
        ));
    }
}

fn spawn_load_slot_row(
    list: &mut ChildSpawnerCommands,
    entry: &SaveSlotEntry,
    browser_state: &SaveBrowserState,
    theme: &UiTheme,
) {
    let slot_str = entry.slot.as_str().to_owned();
    let confirming_delete = browser_state.pending_delete_slot.as_deref() == Some(slot_str.as_str());
    let summary = format!(
        "{}  |  Tick {}  |  {} cr  |  {} bldgs  |  {}",
        entry.header.planet_name,
        entry.header.tick.0,
        format_milli(entry.header.credits_milli, false),
        entry.header.building_count,
        format_utc_timestamp(entry.header.saved_unix_secs),
    );
    let load_badge = (!entry.mod_compatible).then_some("MOD MISMATCH");

    list.spawn((
        Name::new(format!("SaveRow_{slot_str}")),
        Node {
            width: percent(100),
            padding: UiRect::axes(px(12.0), px(8.0)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: px(10.0),
            ..default()
        },
        BackgroundColor(theme.card_bg.to_color()),
        BorderColor::all(theme.button_border.to_color()),
        Pickable::IGNORE,
        children![
            (
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2.0),
                    flex_shrink: 1.0,
                    ..default()
                },
                Pickable::IGNORE,
                children![
                    (
                        Text::new(format!("{} ({})", entry.header.save_name, entry.slot)),
                        theme.text_font(theme.font_size_body_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ),
                    (
                        Text::new(summary),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.text_muted.to_color()),
                        Pickable::IGNORE,
                    ),
                ],
            ),
            (
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(8.0),
                    ..default()
                },
                Pickable::IGNORE,
                children![
                    menu_button_bundle(
                        format!("LoadSlotBtn_{slot_str}"),
                        "Load",
                        load_badge,
                        MenuAction::Saves(SaveMenuAction::LoadSlot(slot_str.clone())),
                        false,
                        false,
                        px(124.0),
                        theme,
                    ),
                    menu_button_bundle(
                        format!("DeleteSlotBtn_{slot_str}"),
                        if confirming_delete {
                            "Confirm?"
                        } else {
                            "Delete"
                        },
                        None,
                        MenuAction::Saves(if confirming_delete {
                            SaveMenuAction::ConfirmDelete(slot_str.clone())
                        } else {
                            SaveMenuAction::ArmDelete(slot_str)
                        }),
                        false,
                        confirming_delete,
                        px(96.0),
                        theme,
                    ),
                ],
            ),
        ],
    ));
}

fn dispatch_save_actions(mut actions: MessageReader<MenuAction>, mut ctx: SaveDispatchCtx<'_, '_>) {
    for action in actions.read() {
        match action {
            MenuAction::ContinueLatestSave => handle_continue_latest_save(&mut ctx),
            MenuAction::Saves(save_action) => match save_action {
                SaveMenuAction::LoadSlot(slot_raw) => handle_load_slot(&mut ctx, slot_raw),
                SaveMenuAction::ArmDelete(slot_raw) => {
                    ctx.browser_state.pending_delete_slot = Some(slot_raw.clone());
                    ctx.browser_state.pending_overwrite_slot = None;
                    ctx.browser_state.status_message = Some((
                        format!("Click 'Confirm?' to permanently delete '{slot_raw}'."),
                        false,
                    ));
                }
                SaveMenuAction::ConfirmDelete(slot_raw) => handle_delete_slot(&mut ctx, slot_raw),
                SaveMenuAction::PickSlotForSave(slot_raw) => {
                    ctx.browser_state.pending_overwrite_slot = None;
                    ctx.browser_state.status_message = None;
                    set_save_slot_field(&mut ctx.fields, slot_raw);
                }
                SaveMenuAction::SaveFromField => handle_save_from_field(&mut ctx, false),
                SaveMenuAction::ConfirmOverwrite => handle_save_from_field(&mut ctx, true),
            },
            _ => {}
        }
    }
}

fn handle_continue_latest_save(ctx: &mut SaveDispatchCtx<'_, '_>) {
    let Some(saves_dir) =
        resolve_active_saves_dir(ctx.saves_root.as_deref(), ctx.user_dirs.as_deref())
    else {
        ctx.toast.error("Saves directory is unavailable");
        return;
    };
    let local_mods = ctx
        .mods
        .as_deref()
        .map_or(&[][..], ModRegistry::active_stamps);
    *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);

    let Some(newest) = ctx.catalog.newest().cloned() else {
        ctx.toast.error("No valid .cpsave files found");
        return;
    };

    match load_slot(&saves_dir, &newest.slot, local_mods) {
        Ok((_header, world, mod_warning)) => {
            let mut config = ActiveSessionConfig::solo_world(world.profile().clone(), world);
            config.required_mod_set_hash = ctx
                .mods
                .as_deref()
                .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
            *ctx.session_config = config;
            if let Some(warning) = mod_warning {
                warn!("{}", warning.message);
                ctx.toast.warn(warning.message);
            }
            ctx.focused.0 = None;
            ctx.next_app_state.set_if_different(AppState::InGame);
        }
        Err(err) => {
            ctx.toast.error(format!("Corrupt save: {err}"));
        }
    }
}

fn handle_load_slot(ctx: &mut SaveDispatchCtx<'_, '_>, slot_raw: &str) {
    let Some(saves_dir) =
        resolve_active_saves_dir(ctx.saves_root.as_deref(), ctx.user_dirs.as_deref())
    else {
        ctx.toast.error("Saves directory is unavailable");
        return;
    };

    let slot = match SlotName::new(slot_raw) {
        Ok(slot) => slot,
        Err(err) => {
            ctx.toast.error(err.to_string());
            ctx.browser_state.status_message = Some((err.to_string(), true));
            return;
        }
    };

    let local_mods = ctx
        .mods
        .as_deref()
        .map_or(&[][..], ModRegistry::active_stamps);
    match load_slot(&saves_dir, &slot, local_mods) {
        Ok((header, world, mod_warning)) => {
            ctx.browser_state.pending_delete_slot = None;
            ctx.browser_state.pending_overwrite_slot = None;
            ctx.browser_state.status_message = None;
            ctx.focused.0 = None;

            if *ctx.app_state.get() == AppState::MainMenu {
                let mut config = ActiveSessionConfig::solo_world(world.profile().clone(), world);
                config.required_mod_set_hash = ctx
                    .mods
                    .as_deref()
                    .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
                *ctx.session_config = config;
                if let Some(warning) = mod_warning {
                    warn!("{}", warning.message);
                    ctx.toast.warn(warning.message);
                }
                ctx.next_app_state.set_if_different(AppState::InGame);
                return;
            }

            if ctx
                .net_session
                .as_deref()
                .is_some_and(NetSessionState::is_networked)
            {
                let msg = "Load Game is only available in Solo mode".to_owned();
                ctx.browser_state.status_message = Some((msg.clone(), true));
                ctx.toast.error(msg);
                return;
            }

            let mut config =
                ActiveSessionConfig::solo_world(world.profile().clone(), world.clone());
            config.required_mod_set_hash = ctx
                .mods
                .as_deref()
                .map_or_else(sim_core::vanilla_mod_set_hash, ModRegistry::mod_set_hash);
            *ctx.session_config = config;

            if let Some(ref mut local_sim) = ctx.local_sim {
                local_sim.replace_world(world);
            }
            if let Some(ref mut pending) = ctx.pending_commands {
                pending.clear();
            }
            ctx.world_reloaded.write(WorldReloaded);
            *ctx.pause_sub_panel = PauseSubPanel::None;
            if let Some(ref mut next_play) = ctx.next_play_state {
                next_play.set_if_different(PlayState::Running);
            }
            if let Some(warning) = mod_warning {
                warn!("{}", warning.message);
                ctx.toast.warn(format!(
                    "Loaded '{}' (Tick {}) — {}",
                    header.save_name, header.tick.0, warning.message
                ));
            } else {
                ctx.toast.info(format!(
                    "Loaded '{}' (Tick {})",
                    header.save_name, header.tick.0
                ));
            }
        }
        Err(err) => {
            let msg = format!("Failed to load '{slot}': {err}");
            ctx.toast.error(msg.clone());
            ctx.browser_state.status_message = Some((msg, true));
            *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);
        }
    }
}

fn handle_delete_slot(ctx: &mut SaveDispatchCtx<'_, '_>, slot_raw: &str) {
    let Some(saves_dir) =
        resolve_active_saves_dir(ctx.saves_root.as_deref(), ctx.user_dirs.as_deref())
    else {
        ctx.toast.error("Saves directory is unavailable");
        return;
    };

    let slot = match SlotName::new(slot_raw) {
        Ok(slot) => slot,
        Err(err) => {
            ctx.toast.error(err.to_string());
            ctx.browser_state.status_message = Some((err.to_string(), true));
            return;
        }
    };

    match delete_slot(&saves_dir, &slot) {
        Ok(()) => {
            ctx.browser_state.pending_delete_slot = None;
            let msg = format!("Deleted save '{slot}'");
            ctx.browser_state.status_message = Some((msg.clone(), false));
            ctx.toast.info(msg);
        }
        Err(err) => {
            ctx.browser_state.pending_delete_slot = None;
            let msg = format!("Delete failed: {err}");
            ctx.browser_state.status_message = Some((msg.clone(), true));
            ctx.toast.error(msg);
        }
    }
    let local_mods = ctx
        .mods
        .as_deref()
        .map_or(&[][..], ModRegistry::active_stamps);
    *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);
}

fn handle_save_from_field(ctx: &mut SaveDispatchCtx<'_, '_>, overwrite_confirmed: bool) {
    let Some(saves_dir) =
        resolve_active_saves_dir(ctx.saves_root.as_deref(), ctx.user_dirs.as_deref())
    else {
        ctx.toast.error("Saves directory is unavailable");
        return;
    };

    let mode = ctx
        .net_session
        .as_deref()
        .map_or(&SessionMode::Solo, |s| &s.mode);
    let world_ref = match mode {
        SessionMode::Solo => ctx.local_sim.as_deref().map(LocalSimWorld::world),
        SessionMode::Host { .. } => ctx.auth_sim.as_deref().map(AuthoritativeSimWorld::world),
        SessionMode::Join { .. } => {
            let msg = "Only the Host or Solo player can save".to_owned();
            ctx.browser_state.status_message = Some((msg.clone(), true));
            ctx.toast.error(msg);
            return;
        }
    };

    let Some(world) = world_ref else {
        ctx.toast.error("No active simulation world to save");
        return;
    };

    let raw_name = ctx
        .fields
        .iter()
        .find(|f| f.id == SAVE_SLOT_FIELD_ID)
        .map(|f| f.value.clone())
        .unwrap_or_default();

    let slot = match SlotName::new(&raw_name) {
        Ok(slot) => slot,
        Err(err) => {
            ctx.browser_state.pending_overwrite_slot = None;
            let msg = err.to_string();
            ctx.browser_state.status_message = Some((msg.clone(), true));
            ctx.toast.error(msg);
            return;
        }
    };

    let local_mods = ctx
        .mods
        .as_deref()
        .map_or(&[][..], ModRegistry::active_stamps);
    *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);
    if !overwrite_confirmed
        && ctx.catalog.contains_slot(&slot)
        && ctx.browser_state.pending_overwrite_slot.as_deref() != Some(slot.as_str())
    {
        ctx.browser_state.pending_overwrite_slot = Some(slot.as_str().to_owned());
        ctx.browser_state.status_message = Some((
            format!("Slot '{slot}' exists. Click 'Confirm Overwrite' to replace it."),
            false,
        ));
        return;
    }

    let display_name = raw_name.trim();
    match save_world_to_slot(
        &saves_dir,
        &slot,
        display_name,
        world,
        now_unix_secs(),
        local_mods,
    ) {
        Ok(entry) => {
            ctx.browser_state.pending_overwrite_slot = None;
            *ctx.catalog = scan_saves_dir(&saves_dir, local_mods);
            let msg = format!(
                "Saved '{}' (Tick {})",
                entry.header.save_name, entry.header.tick.0
            );
            ctx.browser_state.status_message = Some((msg.clone(), false));
            ctx.toast.info(msg);
        }
        Err(err) => {
            ctx.browser_state.pending_overwrite_slot = None;
            let msg = format!("Save failed: {err}");
            ctx.browser_state.status_message = Some((msg.clone(), true));
            ctx.toast.error(msg);
        }
    }
}

fn set_save_slot_field(fields: &mut Query<'_, '_, &'static mut TextField>, value: &str) {
    for mut field in fields.iter_mut() {
        if field.id == SAVE_SLOT_FIELD_ID && field.value != value {
            field.value = value.to_owned();
        }
    }
}

fn sync_save_list_containers(
    mut commands: Commands,
    catalog: Res<SaveCatalog>,
    browser_state: Res<SaveBrowserState>,
    theme: Res<UiTheme>,
    containers: Query<(Entity, &SaveListContainer, Option<&Children>)>,
) {
    if !catalog.is_changed() && !browser_state.is_changed() {
        return;
    }

    for (entity, container, children) in &containers {
        if let Some(children) = children {
            for child in children.iter() {
                commands.entity(child).try_despawn();
            }
        }
        commands.entity(entity).with_children(|list| {
            populate_save_list_children(list, &catalog, &browser_state, container.mode, &theme);
        });
    }
}

fn sync_save_commit_button(
    browser_state: Res<SaveBrowserState>,
    theme: Res<UiTheme>,
    mut buttons: Query<(&mut MenuButton, &mut ButtonSelected, &Children), With<SaveCommitButton>>,
    mut labels: Query<(&mut Text, &mut TextColor)>,
) {
    if !browser_state.is_changed() {
        return;
    }
    let confirming = browser_state.pending_overwrite_slot.is_some();
    for (mut button, mut selected, children) in &mut buttons {
        button.action = MenuAction::Saves(if confirming {
            SaveMenuAction::ConfirmOverwrite
        } else {
            SaveMenuAction::SaveFromField
        });
        selected.0 = confirming;
        if let Some(&label_entity) = children.first()
            && let Ok((mut text, mut color)) = labels.get_mut(label_entity)
        {
            **text = if confirming {
                "Confirm Overwrite".to_owned()
            } else {
                "Save Slot".to_owned()
            };
            color.0 = if confirming {
                theme.accent_amber.to_color()
            } else {
                theme.text_primary.to_color()
            };
        }
    }
}

fn sync_save_status_text(
    browser_state: Res<SaveBrowserState>,
    theme: Res<UiTheme>,
    mut query: Query<
        (&mut Node, &mut Text, &mut TextColor, &mut Visibility),
        With<SavePanelStatusText>,
    >,
) {
    if !browser_state.is_changed() {
        return;
    }
    for (mut node, mut text, mut color, mut vis) in &mut query {
        match &browser_state.status_message {
            Some((msg, is_error)) => {
                node.display = Display::Flex;
                **text = msg.clone();
                color.0 = if *is_error {
                    theme.accent_danger.to_color()
                } else {
                    theme.accent_amber.to_color()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use bevy::state::app::StatesPlugin;
    use net_protocol::{DesyncLogRole, JsonlDesyncLogger};
    use sim_core::{PlanetProfile, SimWorld};

    use crate::save_io::PersistencePlugin;
    use crate::state::{SessionWorldSource, StatePlugin};
    use crate::ui::{AssetsRootDir, MenuUiPlugin};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "chokeprice_save_ui_{label}_{}_{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_profile(id: &str, name: &str, seed: u64) -> PlanetProfile {
        PlanetProfile {
            id: id.to_owned(),
            name: name.to_owned(),
            seed,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        }
    }

    fn build_ui_test_app(temp_dir: &Path, initial_state: AppState, mode: SessionMode) -> App {
        let profile = sample_profile("mars_ui", "Mars UI", 42);
        let mut world = SimWorld::new(profile.clone());
        world.step();

        let session_config = match &mode {
            SessionMode::Solo => ActiveSessionConfig::solo_profile(profile),
            SessionMode::Host { bind_addr, name } => {
                ActiveSessionConfig::host_profile(profile, *bind_addr, name.clone())
            }
            SessionMode::Join {
                server_addr,
                name,
                client_id,
            } => ActiveSessionConfig::join(profile, *server_addr, name.clone(), *client_id),
        };

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_dir.join("missing_assets")))
            .insert_resource(SavesRootDir(temp_dir.to_path_buf()))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(session_config)
            .insert_resource(LocalSimWorld::new(world))
            .init_resource::<PendingCommands>()
            .init_resource::<HudToast>()
            .insert_resource(NetSessionState::from_mode(mode))
            .add_plugins((
                StatePlugin { initial_state },
                PersistencePlugin,
                MenuUiPlugin,
            ));

        app.finish();
        app.cleanup();
        app.update();
        app
    }

    #[test]
    fn load_screen_lists_slot_metadata_and_loads_selected_slot() {
        let temp = TempDirGuard::new("load_browser");
        let mut w1 = SimWorld::new(sample_profile("p1", "Alpha Prime", 10));
        w1.step();
        let mut w2 = SimWorld::new(sample_profile("p2", "Beta Ridge", 20));
        w2.step();
        w2.step();
        w2.step();

        save_world_to_slot(
            temp.path(),
            &SlotName::new("alpha").expect("slot"),
            "Alpha",
            &w1,
            100,
            &[],
        )
        .expect("save alpha");
        save_world_to_slot(
            temp.path(),
            &SlotName::new("beta").expect("slot"),
            "Beta",
            &w2,
            200,
            &[],
        )
        .expect("save beta");

        let mut app = build_ui_test_app(temp.path(), AppState::MainMenu, SessionMode::Solo);
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::LoadGame));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::LoadGame
        );
        assert_eq!(app.world().resource::<SaveCatalog>().entries.len(), 2);

        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::LoadSlot(
                "alpha".to_owned(),
            )));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let SessionWorldSource::PreloadedWorld(ref loaded) =
            app.world().resource::<ActiveSessionConfig>().world_source
        else {
            panic!("expected PreloadedWorld");
        };
        assert_eq!(loaded.profile().id, "p1");
        assert_eq!(loaded.tick().0, 1);
    }

    #[test]
    fn delete_requires_confirmation_and_refreshes_catalog() {
        let temp = TempDirGuard::new("delete_confirm");
        let world = SimWorld::new(sample_profile("p1", "Mars", 5));
        save_world_to_slot(
            temp.path(),
            &SlotName::new("slot_one").expect("slot"),
            "Slot One",
            &world,
            100,
            &[],
        )
        .expect("save");

        let mut app = build_ui_test_app(temp.path(), AppState::MainMenu, SessionMode::Solo);
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::LoadGame));
        app.update();
        app.update();
        assert_eq!(app.world().resource::<SaveCatalog>().entries.len(), 1);

        // First click arms delete without removing the file.
        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::ArmDelete(
                "slot_one".to_owned(),
            )));
        app.update();
        assert!(temp.path().join("slot_one.cpsave").is_file());
        assert_eq!(
            app.world()
                .resource::<SaveBrowserState>()
                .pending_delete_slot
                .as_deref(),
            Some("slot_one")
        );

        // Second click confirms and removes the file + updates SaveCatalog.
        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::ConfirmDelete(
                "slot_one".to_owned(),
            )));
        app.update();
        assert!(!temp.path().join("slot_one.cpsave").exists());
        assert!(app.world().resource::<SaveCatalog>().entries.is_empty());
    }

    #[test]
    fn pause_save_writes_named_slot_and_overwrite_requires_confirm() {
        let temp = TempDirGuard::new("pause_save");
        let mut app = build_ui_test_app(temp.path(), AppState::InGame, SessionMode::Solo);

        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        app.world_mut().write_message(MenuAction::PauseSaveGame);
        app.update();

        assert_eq!(
            *app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::SaveGame
        );

        // Save into a new slot from the TextField.
        for mut field in app
            .world_mut()
            .query::<&mut TextField>()
            .iter_mut(app.world_mut())
        {
            if field.id == SAVE_SLOT_FIELD_ID {
                field.value = "checkpoint_1".to_owned();
            }
        }
        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::SaveFromField));
        app.update();
        assert!(temp.path().join("checkpoint_1.cpsave").is_file());

        // Saving again into the same slot requires overwrite confirmation first.
        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::SaveFromField));
        app.update();
        assert_eq!(
            app.world()
                .resource::<SaveBrowserState>()
                .pending_overwrite_slot
                .as_deref(),
            Some("checkpoint_1")
        );

        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::ConfirmOverwrite));
        app.update();
        assert_eq!(
            app.world()
                .resource::<SaveBrowserState>()
                .pending_overwrite_slot,
            None
        );
    }

    #[test]
    fn pause_load_replaces_world_in_place_bumps_epoch_and_resumes() {
        let temp = TempDirGuard::new("pause_load");
        let mut target_world = SimWorld::new(sample_profile("mars_loaded", "Loaded Mars", 77));
        for _ in 0..9 {
            target_world.step();
        }
        save_world_to_slot(
            temp.path(),
            &SlotName::new("target").expect("slot"),
            "Target",
            &target_world,
            500,
            &[],
        )
        .expect("save target");

        let mut app = build_ui_test_app(temp.path(), AppState::InGame, SessionMode::Solo);
        let epoch_before = app.world().resource::<LocalSimWorld>().snapshot_epoch();

        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        app.world_mut().write_message(MenuAction::PauseLoadGame);
        app.update();
        assert_eq!(
            *app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::LoadGame
        );

        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::LoadSlot(
                "target".to_owned(),
            )));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Running
        );
        assert_eq!(
            *app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::None
        );
        let sim = app.world().resource::<LocalSimWorld>();
        assert!(sim.snapshot_epoch() > epoch_before);
        assert_eq!(sim.world().state_hash(), target_world.state_hash());
        assert_eq!(sim.world().tick().0, 9);
    }

    #[test]
    fn save_disabled_in_join_and_load_disabled_in_coop() {
        let temp = TempDirGuard::new("coop_gate");

        // Join mode: Save Game button disabled & action blocked.
        let mut join_app = build_ui_test_app(
            temp.path(),
            AppState::InGame,
            SessionMode::Join {
                server_addr: "127.0.0.1:5000".parse().expect("addr"),
                name: "Peer".to_owned(),
                client_id: 2,
            },
        );
        join_app
            .world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        join_app.update();

        let mut found_disabled_save = false;
        let mut found_disabled_load = false;
        for btn in join_app
            .world_mut()
            .query::<&MenuButton>()
            .iter(join_app.world())
        {
            if btn.action == MenuAction::PauseSaveGame {
                found_disabled_save = btn.disabled;
            }
            if btn.action == MenuAction::PauseLoadGame {
                found_disabled_load = btn.disabled;
            }
        }
        assert!(found_disabled_save);
        assert!(found_disabled_load);

        join_app
            .world_mut()
            .write_message(MenuAction::PauseSaveGame);
        join_app.update();
        assert_eq!(
            *join_app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::None
        );

        // Host mode: Save Game enabled, Load Game disabled.
        let mut host_app = build_ui_test_app(
            temp.path(),
            AppState::InGame,
            SessionMode::Host {
                bind_addr: "127.0.0.1:0".parse().expect("addr"),
                name: "Host".to_owned(),
            },
        );
        host_app
            .world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        host_app.update();

        let mut host_save_enabled = false;
        let mut host_load_disabled = false;
        for btn in host_app
            .world_mut()
            .query::<&MenuButton>()
            .iter(host_app.world())
        {
            if btn.action == MenuAction::PauseSaveGame {
                host_save_enabled = !btn.disabled;
            }
            if btn.action == MenuAction::PauseLoadGame {
                host_load_disabled = btn.disabled;
            }
        }
        assert!(host_save_enabled);
        assert!(host_load_disabled);

        host_app
            .world_mut()
            .write_message(MenuAction::PauseLoadGame);
        host_app.update();
        assert_eq!(
            *host_app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::None
        );
    }

    #[test]
    fn save_and_load_records_active_mods_and_warns_non_blocking_on_mismatch() {
        let temp = TempDirGuard::new("mod_warn_ui");
        let world = SimWorld::new(sample_profile("mars_mod_warn", "Mars Mod", 13));
        let mod_stamp = sim_core::ModStamp {
            id: "test_pack".to_owned(),
            version: "1.0.0".to_owned(),
            content_hash: [0x5A; 32],
        };
        save_world_to_slot(
            temp.path(),
            &SlotName::new("mod_slot").expect("slot"),
            "Mod Slot",
            &world,
            300,
            std::slice::from_ref(&mod_stamp),
        )
        .expect("save with active_mods");

        // Local client has zero active mods, so SaveCatalog flags MOD MISMATCH yet Load still succeeds with Warning toast.
        let mut app = build_ui_test_app(temp.path(), AppState::MainMenu, SessionMode::Solo);
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::LoadGame));
        app.update();
        app.update();

        let catalog = app.world().resource::<SaveCatalog>();
        assert_eq!(catalog.entries.len(), 1);
        assert_eq!(catalog.entries[0].header.active_mods, vec![mod_stamp]);
        assert!(!catalog.entries[0].mod_compatible);

        app.world_mut()
            .write_message(MenuAction::Saves(SaveMenuAction::LoadSlot(
                "mod_slot".to_owned(),
            )));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        let toast = app.world().resource::<HudToast>();
        assert_eq!(toast.kind, crate::sim::ToastKind::Warning);
        assert!(
            toast
                .message
                .as_deref()
                .is_some_and(|m| m.contains("Mod mismatch warning"))
        );
    }
}
