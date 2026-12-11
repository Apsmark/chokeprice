// SPDX-License-Identifier: MPL-2.0
//! In-game `Esc` pause overlay, sub-panel state, and clean session return/exit UI.

use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;
use server_headless::AuthoritativeSimWorld;

use crate::mods::ModRegistry;
use crate::net::{NetSessionState, SessionMode};
use crate::paths::UserDirs;
use crate::save_io::SaveCatalog;
use crate::settings::UserSettings;
use crate::sim::{HudToast, LocalSimWorld};
use crate::state::{AppState, PlayState};
use crate::ui::save_browser::{
    SaveBrowserState, refresh_catalog_from_env, spawn_pause_load_panel, spawn_pause_save_panel,
};
use crate::ui::settings_menu::{SettingsDraft, spawn_pause_settings_panel};
use crate::ui::widgets::{
    FocusedField, UiEscIntercepted, menu_button_bundle, panel_frame_bundle, screen_backdrop_bundle,
};
use crate::ui::{MenuAction, MenuLayout, SavesRootDir, UiKeyboardSet, UiSyncSet, UiTheme};

/// Root marker for the in-game pause overlay.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PauseMenuRoot;

/// Marker on whichever Pause sub-panel (`SaveGame`, `LoadGame`, `Settings`) is currently spawned.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct PauseSubPanelRoot;

/// Active sub-panel inside [`PlayState::Paused`] so `Esc` closes sub-panels before resuming.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseSubPanel {
    #[default]
    None,
    SaveGame,
    LoadGame,
    Settings,
}

/// Register pause overlay spawning, `Esc` priority handling, and pause cleanup.
pub(crate) fn register_pause_menu_plugin(app: &mut App) {
    app.register_type::<PauseMenuRoot>()
        .register_type::<PauseSubPanelRoot>()
        .init_resource::<PauseSubPanel>()
        .add_systems(OnEnter(PlayState::Paused), spawn_pause_menu)
        .add_systems(OnExit(PlayState::Paused), reset_pause_state)
        .add_systems(OnExit(AppState::InGame), reset_pause_state)
        .add_systems(
            Update,
            handle_pause_escape
                .in_set(UiKeyboardSet::EscapeHandlers)
                .run_if(in_state(AppState::InGame)),
        )
        .add_systems(
            Update,
            sync_pause_sub_panel
                .in_set(UiSyncSet::DomainState)
                .run_if(in_state(AppState::InGame).and_then(in_state(PlayState::Paused))),
        );
}

fn reset_pause_state(mut sub_panel: ResMut<PauseSubPanel>, mut focused: ResMut<FocusedField>) {
    *sub_panel = PauseSubPanel::None;
    focused.0 = None;
}

fn handle_pause_escape(
    keys: Res<ButtonInput<KeyCode>>,
    esc_intercepted: Res<UiEscIntercepted>,
    play_state: Res<State<PlayState>>,
    mut next_play_state: ResMut<NextState<PlayState>>,
    mut sub_panel: ResMut<PauseSubPanel>,
) {
    if !keys.just_pressed(KeyCode::Escape) || esc_intercepted.0 {
        return;
    }

    if *sub_panel != PauseSubPanel::None {
        *sub_panel = PauseSubPanel::None;
        return;
    }

    let target = match play_state.get() {
        PlayState::Running => PlayState::Paused,
        PlayState::Paused => PlayState::Running,
    };
    next_play_state.set_if_different(target);
}

fn spawn_pause_menu(
    mut commands: Commands,
    theme: Res<UiTheme>,
    layout: Res<MenuLayout>,
    session: Option<Res<NetSessionState>>,
) {
    let is_networked = session
        .as_deref()
        .is_some_and(NetSessionState::is_networked);
    let is_join = matches!(
        session.as_deref().map(|s| &s.mode),
        Some(SessionMode::Join { .. })
    );
    let (subtitle, subtitle_color) = if is_networked {
        (
            "Co-op Lockstep Active | Local input paused (network ticks active)",
            theme.accent_amber.to_color(),
        )
    } else {
        (
            "Solo Session | Simulation paused",
            theme.text_secondary.to_color(),
        )
    };

    commands
        .spawn((
            screen_backdrop_bundle("PauseMenuRoot", &theme, true, Some(20)),
            PauseMenuRoot,
            DespawnOnExit(PlayState::Paused),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "PauseMenuPanel",
                &theme,
                400.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("PauseMenuTitle"),
                    Text::new(layout.pause_title.clone()),
                    theme.text_font(theme.font_size_heading_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("PauseMenuSubtitle"),
                    Text::new(subtitle),
                    theme.text_font(theme.font_size_small_px),
                    TextColor(subtitle_color),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("PauseMenuDivider"),
                    Node {
                        width: percent(100),
                        height: px(1.0),
                        margin: UiRect::vertical(px(4.0)),
                        ..default()
                    },
                    BackgroundColor(theme.panel_border.to_color()),
                    Pickable::IGNORE,
                ));

                for item in &layout.pause_items {
                    let (disabled, badge) = match item.action {
                        MenuAction::PauseSaveGame if is_join => (true, Some("HOST ONLY")),
                        MenuAction::PauseLoadGame if is_networked => (true, Some("SOLO ONLY")),
                        _ => (!item.enabled, item.badge.as_deref()),
                    };
                    panel.spawn(menu_button_bundle(
                        format!("PauseMenuButton_{}", item.id),
                        item.label.clone(),
                        badge,
                        item.action.clone(),
                        disabled,
                        false,
                        percent(100),
                        &theme,
                    ));
                }
            });
        });
}

#[derive(SystemParam)]
struct PauseSubPanelEnv<'w> {
    saves_root: Option<Res<'w, SavesRootDir>>,
    user_dirs: Option<Res<'w, UserDirs>>,
    mods: Option<Res<'w, ModRegistry>>,
    catalog: ResMut<'w, SaveCatalog>,
    browser_state: ResMut<'w, SaveBrowserState>,
    local_sim: Option<Res<'w, LocalSimWorld>>,
    auth_sim: Option<Res<'w, AuthoritativeSimWorld>>,
    session: Option<Res<'w, NetSessionState>>,
    settings: Res<'w, UserSettings>,
    settings_draft: ResMut<'w, SettingsDraft>,
    toast: Res<'w, HudToast>,
}

fn sync_pause_sub_panel(
    mut commands: Commands,
    sub_panel: Res<PauseSubPanel>,
    existing: Query<Entity, With<PauseSubPanelRoot>>,
    mut pause_roots: Query<&mut Visibility, With<PauseMenuRoot>>,
    theme: Res<UiTheme>,
    mut focused: ResMut<FocusedField>,
    mut env: PauseSubPanelEnv<'_>,
) {
    if !sub_panel.is_changed() {
        return;
    }

    for entity in &existing {
        commands.entity(entity).try_despawn();
    }
    focused.0 = None;

    let root_vis = if *sub_panel == PauseSubPanel::None {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut vis in &mut pause_roots {
        *vis = root_vis;
    }

    match *sub_panel {
        PauseSubPanel::None => {}
        PauseSubPanel::SaveGame => {
            refresh_catalog_from_env(
                env.saves_root.as_deref(),
                env.user_dirs.as_deref(),
                env.mods.as_deref(),
                &mut env.catalog,
            );
            *env.browser_state = SaveBrowserState::default();
            spawn_pause_save_panel(
                &mut commands,
                &theme,
                &env.catalog,
                &env.browser_state,
                env.local_sim.as_deref(),
                env.auth_sim.as_deref(),
                env.session.as_deref(),
            );
        }
        PauseSubPanel::LoadGame => {
            refresh_catalog_from_env(
                env.saves_root.as_deref(),
                env.user_dirs.as_deref(),
                env.mods.as_deref(),
                &mut env.catalog,
            );
            *env.browser_state = SaveBrowserState::default();
            spawn_pause_load_panel(&mut commands, &theme, &env.catalog, &env.browser_state);
        }
        PauseSubPanel::Settings => {
            spawn_pause_settings_panel(
                &mut commands,
                &theme,
                &env.settings,
                &mut env.settings_draft,
                &env.toast,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyboardInput};
    use bevy::state::app::StatesPlugin;
    use net_protocol::{DesyncLogRole, JsonlDesyncLogger};
    use sim_core::PlanetProfile;

    use crate::net::NetSessionState;
    use crate::sim::HudToast;
    use crate::state::{ActiveSessionConfig, StatePlugin};
    use crate::ui::widgets::{InputFilter, TextField, text_field_bundle};
    use crate::ui::{MenuAction, MenuUiPlugin};

    fn build_pause_test_app() -> App {
        let profile = PlanetProfile {
            id: "mars_test".to_owned(),
            name: "Mars Test".to_owned(),
            seed: 42,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(profile))
            .init_resource::<HudToast>()
            .init_resource::<NetSessionState>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::InGame,
                },
                MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    fn press_and_release_escape(app: &mut App) {
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Released,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    #[test]
    fn escape_priority_defocuses_field_before_toggling_play_state_paused_and_resumed() {
        let mut app = build_pause_test_app();
        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Running
        );

        // Spawn a focused TextField and press Esc: field must unfocus WITHOUT pausing.
        let theme = app.world().resource::<UiTheme>().clone();
        app.world_mut().spawn(text_field_bundle(
            "TestField",
            TextField {
                id: "modal_input",
                value: String::new(),
                placeholder: "name".to_owned(),
                max_len: 16,
                filter: InputFilter::AnyPrintable,
            },
            200.0,
            &theme,
        ));
        app.world_mut().resource_mut::<FocusedField>().0 = Some("modal_input");

        press_and_release_escape(&mut app);

        assert_eq!(app.world().resource::<FocusedField>().0, None);
        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Running
        );

        // Second Esc (no focused field) pauses and spawns PauseMenuRoot.
        press_and_release_escape(&mut app);

        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Paused
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<PauseMenuRoot>>()
                .iter(app.world())
                .count(),
            1
        );

        // Sub-panel closes on Esc before resuming.
        *app.world_mut().resource_mut::<PauseSubPanel>() = PauseSubPanel::Settings;
        press_and_release_escape(&mut app);
        assert_eq!(
            *app.world().resource::<PauseSubPanel>(),
            PauseSubPanel::None
        );
        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Paused
        );

        // Final Esc resumes Running and despawns PauseMenuRoot.
        press_and_release_escape(&mut app);
        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Running
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<PauseMenuRoot>>()
                .iter(app.world())
                .count(),
            0
        );
    }

    #[test]
    fn pause_return_to_menu_and_exit_to_desktop_clean_up_session_and_emit_app_exit() {
        let mut app = build_pause_test_app();

        // Pause -> ReturnToMainMenu transitions back to MainMenu cleanly.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        app.world_mut().write_message(MenuAction::ReturnToMainMenu);
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<PauseMenuRoot>>()
                .iter(app.world())
                .count(),
            0
        );

        // ExitToDesktop emits AppExit::Success.
        app.world_mut().write_message(MenuAction::ExitToDesktop);
        app.update();
        let exit_messages = app.world().resource::<Messages<AppExit>>();
        let mut cursor = exit_messages.get_cursor();
        let exits: Vec<AppExit> = cursor.read(exit_messages).cloned().collect();
        assert!(matches!(exits.as_slice(), [AppExit::Success]));
    }
}
