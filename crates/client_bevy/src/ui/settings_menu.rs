// SPDX-License-Identifier: MPL-2.0
//! Shared Settings panel accessible from both Main Menu (`MenuScreen::Settings`) and Pause overlay.

use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;

use crate::paths::UserDirs;
use crate::settings::{RESOLUTION_PRESETS, UserSettings};
use crate::sim::HudToast;
use crate::state::{AppState, MenuScreen, PlayState};
use crate::ui::pause_menu::{PauseSubPanel, PauseSubPanelRoot};
use crate::ui::widgets::{
    FocusedField, InputFilter, StepperControl, TextField, ToggleControl, menu_button_bundle,
    panel_frame_bundle, screen_backdrop_bundle, stepper_control_bundle, text_field_bundle,
    toggle_control_bundle,
};
use crate::ui::{
    MenuAction, SettingsCycleField, SettingsMenuAction, UiSyncSet, UiSystemSet, UiTheme,
    menu_toast_banner_bundle,
};

const ID_VSYNC: &str = "settings_vsync";
const ID_INVERT_ZOOM: &str = "settings_invert_zoom";
const ID_AUDIO_MUTED: &str = "settings_audio_muted";

const ID_UI_SCALE: &str = "settings_ui_scale";
const ID_PAN_SPEED: &str = "settings_pan_speed";
const ID_ZOOM_SENS: &str = "settings_zoom_sens";
const ID_AUTOSAVE: &str = "settings_autosave";
const ID_MASTER_VOL: &str = "settings_master_vol";
const ID_MUSIC_VOL: &str = "settings_music_vol";
const ID_SFX_VOL: &str = "settings_sfx_vol";
const ID_MP_PORT: &str = "settings_mp_port";

const ID_PLAYER_NAME: &str = "settings_player_name";
const ID_JOIN_ADDR: &str = "settings_join_addr";

/// Root marker for the Settings screen / Pause Settings sub-panel.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct SettingsMenuRoot;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct WindowModeValueText;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct ResolutionValueText;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct SettingsStatusText;

/// Uncommitted draft edited by Settings UI widgets until **Apply / Save** or **Back**.
#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub struct SettingsDraft {
    pub settings: UserSettings,
    pub status_message: Option<(String, bool)>,
}

#[derive(SystemParam)]
struct SettingsDispatchCtx<'w, 's> {
    app_state: Res<'w, State<AppState>>,
    next_menu_screen: Option<ResMut<'w, NextState<MenuScreen>>>,
    pause_sub_panel: ResMut<'w, PauseSubPanel>,
    focused: ResMut<'w, FocusedField>,
    user_settings: ResMut<'w, UserSettings>,
    user_dirs: Option<Res<'w, UserDirs>>,
    draft: ResMut<'w, SettingsDraft>,
    toast: ResMut<'w, HudToast>,
    toggles: Query<'w, 's, &'static mut ToggleControl>,
    steppers: Query<'w, 's, &'static mut StepperControl>,
    fields: Query<'w, 's, &'static mut TextField>,
}

/// Register Settings screen lifecycle, action dispatch, and widget-to-draft syncing.
pub(crate) fn register_settings_menu_plugin(app: &mut App) {
    app.register_type::<SettingsMenuRoot>()
        .register_type::<WindowModeValueText>()
        .register_type::<ResolutionValueText>()
        .register_type::<SettingsStatusText>()
        .init_resource::<SettingsDraft>()
        .add_systems(OnEnter(MenuScreen::Settings), spawn_main_settings_screen)
        .add_systems(OnExit(MenuScreen::Settings), clear_settings_focus)
        .add_systems(
            Update,
            dispatch_settings_actions
                .in_set(UiSystemSet::DispatchActions)
                .run_if(on_message::<MenuAction>),
        )
        .add_systems(
            Update,
            (sync_widgets_into_draft, sync_settings_cycle_and_status)
                .chain()
                .in_set(UiSyncSet::DomainState),
        );
}

fn clear_settings_focus(mut focused: ResMut<FocusedField>) {
    if matches!(focused.0, Some(ID_PLAYER_NAME | ID_JOIN_ADDR)) {
        focused.0 = None;
    }
}

fn spawn_main_settings_screen(
    mut commands: Commands,
    theme: Res<UiTheme>,
    settings: Res<UserSettings>,
    mut draft: ResMut<SettingsDraft>,
    toast: Res<HudToast>,
) {
    draft.settings = settings.clone();
    draft.status_message = None;

    commands
        .spawn((
            screen_backdrop_bundle("SettingsMenuRoot", &theme, false, None),
            SettingsMenuRoot,
            DespawnOnExit(MenuScreen::Settings),
        ))
        .with_children(|root| {
            spawn_settings_panel(root, &theme, &draft, &toast);
        });
}

/// Spawn the shared Settings panel inside the Pause overlay (`PauseSubPanel::Settings`).
pub(crate) fn spawn_pause_settings_panel(
    commands: &mut Commands,
    theme: &UiTheme,
    settings: &UserSettings,
    draft: &mut SettingsDraft,
    toast: &HudToast,
) {
    draft.settings = settings.clone();
    draft.status_message = None;

    commands
        .spawn((
            screen_backdrop_bundle("PauseSettingsRoot", theme, true, Some(21)),
            PauseSubPanelRoot,
            SettingsMenuRoot,
            DespawnOnExit(PlayState::Paused),
        ))
        .with_children(|root| {
            spawn_settings_panel(root, theme, draft, toast);
        });
}

fn spawn_settings_panel(
    root: &mut ChildSpawnerCommands,
    theme: &UiTheme,
    draft: &SettingsDraft,
    toast: &HudToast,
) {
    let s = &draft.settings;
    let col_w = px(420.0);

    root.spawn(panel_frame_bundle("SettingsPanel", theme, 920.0, 8.0))
        .with_children(|panel| {
            panel.spawn((
                Name::new("SettingsHeading"),
                Text::new("SETTINGS"),
                theme.text_font(theme.font_size_heading_px),
                TextColor(theme.text_title.to_color()),
                Pickable::IGNORE,
            ));

            panel.spawn(menu_toast_banner_bundle(theme, toast));

            panel.spawn((
                Name::new("SettingsColumns"),
                Node {
                    width: percent(100),
                    max_height: vh(70.0),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::FlexStart,
                    column_gap: px(16.0),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
                Pickable::IGNORE,
                children![
                    (
                        Name::new("SettingsLeftColumn"),
                        Node {
                            width: col_w,
                            flex_direction: FlexDirection::Column,
                            row_gap: px(6.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                        children![
                            section_header("DISPLAY", theme),
                            cycle_row_bundle(
                                "SettingsWindowMode",
                                "Window Mode",
                                s.display.window_mode.label(),
                                WindowModeValueText,
                                SettingsCycleField::WindowMode,
                                420.0,
                                theme,
                            ),
                            cycle_row_bundle(
                                "SettingsResolution",
                                "Resolution",
                                format_resolution(s.display.resolution),
                                ResolutionValueText,
                                SettingsCycleField::Resolution,
                                420.0,
                                theme,
                            ),
                            toggle_control_bundle(
                                "SettingsVsyncToggle",
                                "VSync",
                                ToggleControl {
                                    id: ID_VSYNC,
                                    value: s.display.vsync,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            stepper_control_bundle(
                                "SettingsUiScaleStepper",
                                "UI Scale (%)",
                                StepperControl {
                                    id: ID_UI_SCALE,
                                    value: i64::from(s.display.ui_scale_percent),
                                    min: 50,
                                    max: 200,
                                    step: 25,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            section_header("CONTROLS", theme),
                            stepper_control_bundle(
                                "SettingsPanSpeedStepper",
                                "Pan Speed (%)",
                                StepperControl {
                                    id: ID_PAN_SPEED,
                                    value: i64::from(s.controls.pan_speed_percent),
                                    min: 25,
                                    max: 400,
                                    step: 25,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            stepper_control_bundle(
                                "SettingsZoomSensStepper",
                                "Zoom Sensitivity (%)",
                                StepperControl {
                                    id: ID_ZOOM_SENS,
                                    value: i64::from(s.controls.zoom_sensitivity_percent),
                                    min: 25,
                                    max: 400,
                                    step: 25,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            toggle_control_bundle(
                                "SettingsInvertZoomToggle",
                                "Invert Zoom Scroll",
                                ToggleControl {
                                    id: ID_INVERT_ZOOM,
                                    value: s.controls.invert_zoom,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                        ],
                    ),
                    (
                        Name::new("SettingsRightColumn"),
                        Node {
                            width: col_w,
                            flex_direction: FlexDirection::Column,
                            row_gap: px(6.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                        children![
                            section_header("GAMEPLAY", theme),
                            stepper_control_bundle(
                                "SettingsAutosaveStepper",
                                "Solo Autosave (mins, 0=Off)",
                                StepperControl {
                                    id: ID_AUTOSAVE,
                                    value: i64::from(s.gameplay.autosave_interval_mins),
                                    min: 0,
                                    max: 60,
                                    step: 1,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            section_header("AUDIO", theme),
                            stepper_control_bundle(
                                "SettingsMasterVolStepper",
                                "Master Volume (%)",
                                StepperControl {
                                    id: ID_MASTER_VOL,
                                    value: i64::from(s.audio.master_volume_percent),
                                    min: 0,
                                    max: 100,
                                    step: 10,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            stepper_control_bundle(
                                "SettingsMusicVolStepper",
                                "Music Volume (%)",
                                StepperControl {
                                    id: ID_MUSIC_VOL,
                                    value: i64::from(s.audio.music_volume_percent),
                                    min: 0,
                                    max: 100,
                                    step: 10,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            stepper_control_bundle(
                                "SettingsSfxVolStepper",
                                "SFX Volume (%)",
                                StepperControl {
                                    id: ID_SFX_VOL,
                                    value: i64::from(s.audio.sfx_volume_percent),
                                    min: 0,
                                    max: 100,
                                    step: 10,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            toggle_control_bundle(
                                "SettingsMuteToggle",
                                "Mute Audio",
                                ToggleControl {
                                    id: ID_AUDIO_MUTED,
                                    value: s.audio.muted,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            section_header("MULTIPLAYER DEFAULTS", theme),
                            field_label("Player Name", theme),
                            text_field_bundle(
                                "SettingsPlayerNameField",
                                TextField {
                                    id: ID_PLAYER_NAME,
                                    value: s.multiplayer.player_name.clone(),
                                    placeholder: "Player".to_owned(),
                                    max_len: 16,
                                    filter: InputFilter::AsciiIdent,
                                },
                                420.0,
                                theme,
                            ),
                            stepper_control_bundle(
                                "SettingsDefaultPortStepper",
                                "Default Host Port",
                                StepperControl {
                                    id: ID_MP_PORT,
                                    value: i64::from(s.multiplayer.default_port),
                                    min: 1024,
                                    max: 65535,
                                    step: 1,
                                    disabled: false,
                                },
                                420.0,
                                theme,
                            ),
                            field_label("Last Join Address", theme),
                            text_field_bundle(
                                "SettingsJoinAddrField",
                                TextField {
                                    id: ID_JOIN_ADDR,
                                    value: s.multiplayer.last_join_addr.clone(),
                                    placeholder: "127.0.0.1:5000".to_owned(),
                                    max_len: 48,
                                    filter: InputFilter::HostPort,
                                },
                                420.0,
                                theme,
                            ),
                        ],
                    ),
                ],
            ));

            #[cfg(not(feature = "audio"))]
            panel.spawn((
                Name::new("AudioFeatureNotice"),
                Text::new(
                    "Note: audio output is disabled in this build (compile with `--features audio`); volume levels still persist.",
                ),
                theme.text_font(theme.font_size_small_px),
                TextColor(theme.text_muted.to_color()),
                Pickable::IGNORE,
            ));

            panel.spawn((
                Name::new("SettingsStatusText"),
                SettingsStatusText,
                Visibility::Hidden,
                Node {
                    display: Display::None,
                    ..default()
                },
                Text::new(String::new()),
                theme.text_font(theme.font_size_small_px),
                TextColor(theme.accent_ok.to_color()),
                Pickable::IGNORE,
            ));

            panel.spawn((
                Name::new("SettingsActionBar"),
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    margin: UiRect::top(px(6.0)),
                    ..default()
                },
                Pickable::IGNORE,
                children![
                    menu_button_bundle(
                        "SettingsBackBtn".to_owned(),
                        "Back",
                        Some("ESC"),
                        MenuAction::Settings(SettingsMenuAction::Back),
                        false,
                        false,
                        px(170.0),
                        theme,
                    ),
                    (
                        Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: px(10.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                        children![
                            menu_button_bundle(
                                "SettingsResetBtn".to_owned(),
                                "Reset to Defaults",
                                None,
                                MenuAction::Settings(SettingsMenuAction::ResetDefaults),
                                false,
                                false,
                                px(220.0),
                                theme,
                            ),
                            menu_button_bundle(
                                "SettingsApplyBtn".to_owned(),
                                "Apply / Save",
                                None,
                                MenuAction::Settings(SettingsMenuAction::Apply),
                                false,
                                true,
                                px(210.0),
                                theme,
                            ),
                        ],
                    ),
                ],
            ));
        });
}

fn section_header(title: &'static str, theme: &UiTheme) -> impl Bundle {
    (
        Text::new(title),
        theme.text_font(theme.font_size_small_px),
        TextColor(theme.accent_amber.to_color()),
        Pickable::IGNORE,
    )
}

fn field_label(title: &'static str, theme: &UiTheme) -> impl Bundle {
    (
        Text::new(title),
        theme.text_font(theme.font_size_small_px),
        TextColor(theme.text_secondary.to_color()),
        Pickable::IGNORE,
    )
}

fn cycle_row_bundle<M: Component>(
    name: &'static str,
    label: &'static str,
    initial_value: impl Into<String>,
    marker: M,
    field: SettingsCycleField,
    width_px: f32,
    theme: &UiTheme,
) -> impl Bundle {
    (
        Name::new(name),
        Node {
            width: px(width_px),
            height: px(theme.button_height_px),
            padding: UiRect::axes(px(14.0), px(6.0)),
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
                Text::new(label),
                theme.text_font(theme.font_size_body_px),
                TextColor(theme.text_primary.to_color()),
                Pickable::IGNORE,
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
                        format!("{name}_Prev"),
                        "<",
                        None,
                        MenuAction::Settings(SettingsMenuAction::Cycle(field, -1)),
                        false,
                        false,
                        px(36.0),
                        theme,
                    ),
                    (
                        marker,
                        Text::new(initial_value.into()),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ),
                    menu_button_bundle(
                        format!("{name}_Next"),
                        ">",
                        None,
                        MenuAction::Settings(SettingsMenuAction::Cycle(field, 1)),
                        false,
                        false,
                        px(36.0),
                        theme,
                    ),
                ],
            ),
        ],
    )
}

fn format_resolution(res: (u32, u32)) -> String {
    format!("{}x{}", res.0, res.1)
}

fn cycle_resolution(current: (u32, u32), delta: i8) -> (u32, u32) {
    let idx = RESOLUTION_PRESETS
        .iter()
        .position(|&preset| preset == current)
        .unwrap_or(0) as isize;
    let step = if delta < 0 { -1 } else { 1 };
    let next = (idx + step).rem_euclid(RESOLUTION_PRESETS.len() as isize) as usize;
    RESOLUTION_PRESETS[next]
}

fn dispatch_settings_actions(
    mut actions: MessageReader<MenuAction>,
    mut ctx: SettingsDispatchCtx<'_, '_>,
) {
    for action in actions.read() {
        let MenuAction::Settings(settings_action) = action else {
            continue;
        };

        match settings_action {
            SettingsMenuAction::Cycle(field, delta) => match field {
                SettingsCycleField::WindowMode => {
                    ctx.draft.settings.display.window_mode =
                        ctx.draft.settings.display.window_mode.cycle(*delta);
                    ctx.draft.status_message = None;
                }
                SettingsCycleField::Resolution => {
                    ctx.draft.settings.display.resolution =
                        cycle_resolution(ctx.draft.settings.display.resolution, *delta);
                    ctx.draft.status_message = None;
                }
            },
            SettingsMenuAction::ResetDefaults => {
                ctx.focused.0 = None;
                ctx.draft.settings = UserSettings::default();
                push_settings_to_widgets(
                    &ctx.draft.settings,
                    &mut ctx.toggles,
                    &mut ctx.steppers,
                    &mut ctx.fields,
                );
                ctx.draft.status_message = Some((
                    "Reset to defaults (click Apply / Save to commit).".to_owned(),
                    false,
                ));
            }
            SettingsMenuAction::Apply => {
                ctx.focused.0 = None;
                pull_text_fields_into_draft(&ctx.fields, &mut ctx.draft.settings);
                let committed = ctx.draft.settings.clone().sanitized();
                ctx.draft.settings = committed.clone();
                *ctx.user_settings = committed.clone();
                push_settings_to_widgets(
                    &committed,
                    &mut ctx.toggles,
                    &mut ctx.steppers,
                    &mut ctx.fields,
                );

                if let Some(ref dirs) = ctx.user_dirs {
                    match committed.persist(dirs) {
                        Ok(()) => {
                            ctx.draft.status_message = None;
                            ctx.toast.info("Settings applied and saved");
                        }
                        Err(err) => {
                            let msg = format!("Settings applied, save failed: {err}");
                            ctx.draft.status_message = Some((msg.clone(), true));
                            ctx.toast.error(msg);
                        }
                    }
                } else {
                    ctx.draft.status_message = None;
                    ctx.toast
                        .info("Settings applied (not persisted without UserDirs)");
                }
            }
            SettingsMenuAction::Back => {
                ctx.focused.0 = None;
                ctx.draft.settings = ctx.user_settings.clone();
                ctx.draft.status_message = None;
                if *ctx.app_state.get() == AppState::MainMenu
                    && let Some(ref mut next) = ctx.next_menu_screen
                {
                    next.set_if_different(MenuScreen::Home);
                } else {
                    *ctx.pause_sub_panel = PauseSubPanel::None;
                }
            }
        }
    }
}

fn pull_text_fields_into_draft(
    fields: &Query<'_, '_, &'static mut TextField>,
    settings: &mut UserSettings,
) {
    for field in fields.iter() {
        match field.id {
            ID_PLAYER_NAME => settings.multiplayer.player_name = field.value.clone(),
            ID_JOIN_ADDR => settings.multiplayer.last_join_addr = field.value.clone(),
            _ => {}
        }
    }
}

fn push_settings_to_widgets(
    settings: &UserSettings,
    toggles: &mut Query<'_, '_, &'static mut ToggleControl>,
    steppers: &mut Query<'_, '_, &'static mut StepperControl>,
    fields: &mut Query<'_, '_, &'static mut TextField>,
) {
    for mut toggle in toggles.iter_mut() {
        let target = match toggle.id {
            ID_VSYNC => Some(settings.display.vsync),
            ID_INVERT_ZOOM => Some(settings.controls.invert_zoom),
            ID_AUDIO_MUTED => Some(settings.audio.muted),
            _ => None,
        };
        if let Some(val) = target
            && toggle.value != val
        {
            toggle.value = val;
        }
    }

    for mut stepper in steppers.iter_mut() {
        let target = match stepper.id {
            ID_UI_SCALE => Some(i64::from(settings.display.ui_scale_percent)),
            ID_PAN_SPEED => Some(i64::from(settings.controls.pan_speed_percent)),
            ID_ZOOM_SENS => Some(i64::from(settings.controls.zoom_sensitivity_percent)),
            ID_AUTOSAVE => Some(i64::from(settings.gameplay.autosave_interval_mins)),
            ID_MASTER_VOL => Some(i64::from(settings.audio.master_volume_percent)),
            ID_MUSIC_VOL => Some(i64::from(settings.audio.music_volume_percent)),
            ID_SFX_VOL => Some(i64::from(settings.audio.sfx_volume_percent)),
            ID_MP_PORT => Some(i64::from(settings.multiplayer.default_port)),
            _ => None,
        };
        if let Some(val) = target
            && stepper.value != val
        {
            stepper.value = val;
        }
    }

    for mut field in fields.iter_mut() {
        let target = match field.id {
            ID_PLAYER_NAME => Some(settings.multiplayer.player_name.as_str()),
            ID_JOIN_ADDR => Some(settings.multiplayer.last_join_addr.as_str()),
            _ => None,
        };
        if let Some(val) = target
            && field.value != val
        {
            field.value = val.to_owned();
        }
    }
}

fn sync_widgets_into_draft(
    changed_toggles: Query<&ToggleControl, Changed<ToggleControl>>,
    changed_steppers: Query<&StepperControl, Changed<StepperControl>>,
    changed_fields: Query<&TextField, Changed<TextField>>,
    mut draft: ResMut<SettingsDraft>,
) {
    for toggle in &changed_toggles {
        match toggle.id {
            ID_VSYNC => draft.settings.display.vsync = toggle.value,
            ID_INVERT_ZOOM => draft.settings.controls.invert_zoom = toggle.value,
            ID_AUDIO_MUTED => draft.settings.audio.muted = toggle.value,
            _ => {}
        }
    }
    for stepper in &changed_steppers {
        let v = stepper.value.max(0) as u32;
        match stepper.id {
            ID_UI_SCALE => draft.settings.display.ui_scale_percent = v,
            ID_PAN_SPEED => draft.settings.controls.pan_speed_percent = v,
            ID_ZOOM_SENS => draft.settings.controls.zoom_sensitivity_percent = v,
            ID_AUTOSAVE => draft.settings.gameplay.autosave_interval_mins = v,
            ID_MASTER_VOL => draft.settings.audio.master_volume_percent = v,
            ID_MUSIC_VOL => draft.settings.audio.music_volume_percent = v,
            ID_SFX_VOL => draft.settings.audio.sfx_volume_percent = v,
            ID_MP_PORT => {
                draft.settings.multiplayer.default_port = stepper.value.clamp(1, 65535) as u16;
            }
            _ => {}
        }
    }
    for field in &changed_fields {
        match field.id {
            ID_PLAYER_NAME => draft.settings.multiplayer.player_name = field.value.clone(),
            ID_JOIN_ADDR => draft.settings.multiplayer.last_join_addr = field.value.clone(),
            _ => {}
        }
    }
}

type WindowModeTextFilter = (
    With<WindowModeValueText>,
    Without<ResolutionValueText>,
    Without<SettingsStatusText>,
);
type ResolutionTextFilter = (
    With<ResolutionValueText>,
    Without<WindowModeValueText>,
    Without<SettingsStatusText>,
);
type StatusTextFilter = (
    With<SettingsStatusText>,
    Without<WindowModeValueText>,
    Without<ResolutionValueText>,
);

fn sync_settings_cycle_and_status(
    draft: Res<SettingsDraft>,
    theme: Res<UiTheme>,
    mut mode_q: Query<&mut Text, WindowModeTextFilter>,
    mut res_q: Query<&mut Text, ResolutionTextFilter>,
    mut status_q: Query<(&mut Node, &mut Text, &mut TextColor, &mut Visibility), StatusTextFilter>,
) {
    if !draft.is_changed() {
        return;
    }

    for mut text in &mut mode_q {
        **text = draft.settings.display.window_mode.label().to_owned();
    }
    for mut text in &mut res_q {
        **text = format_resolution(draft.settings.display.resolution);
    }
    for (mut node, mut text, mut color, mut vis) in &mut status_q {
        match &draft.status_message {
            Some((msg, is_error)) => {
                node.display = Display::Flex;
                **text = msg.clone();
                color.0 = if *is_error {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use bevy::state::app::StatesPlugin;
    use net_protocol::{DesyncLogRole, JsonlDesyncLogger};
    use sim_core::PlanetProfile;

    use crate::camera::CameraTuning;
    use crate::net::NetSessionState;
    use crate::settings::{UserSettingsPlugin, WindowModeSetting};
    use crate::state::{ActiveSessionConfig, StatePlugin};
    use crate::ui::{AssetsRootDir, MenuUiPlugin, SavesRootDir};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "chokeprice_settings_ui_{label}_{}_{seq}",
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

    fn build_settings_test_app(temp_dir: &Path) -> (App, UserDirs) {
        let profile = PlanetProfile {
            id: "mars_set".to_owned(),
            name: "Mars Set".to_owned(),
            seed: 7,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        };
        let dirs = UserDirs {
            config_dir: temp_dir.join("config"),
            saves_dir: temp_dir.join("saves"),
            mods_dir: temp_dir.join("mods"),
        };

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(AssetsRootDir(temp_dir.join("missing_assets")))
            .insert_resource(SavesRootDir(dirs.saves_dir.clone()))
            .insert_resource(dirs.clone())
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test"))
            .insert_resource(ActiveSessionConfig::solo_profile(profile))
            .init_resource::<HudToast>()
            .init_resource::<NetSessionState>()
            .init_resource::<UserSettings>()
            .add_plugins((
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                UserSettingsPlugin,
                MenuUiPlugin,
            ));

        app.finish();
        app.cleanup();
        app.update();
        (app, dirs)
    }

    #[test]
    fn apply_commits_draft_persists_and_triggers_live_apply() {
        let temp = TempDirGuard::new("apply");
        let (mut app, dirs) = build_settings_test_app(temp.path());

        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Settings));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Settings
        );

        app.world_mut()
            .write_message(MenuAction::Settings(SettingsMenuAction::Cycle(
                SettingsCycleField::WindowMode,
                1,
            )));
        app.world_mut()
            .resource_mut::<SettingsDraft>()
            .settings
            .controls
            .pan_speed_percent = 200;
        app.world_mut()
            .resource_mut::<SettingsDraft>()
            .settings
            .display
            .ui_scale_percent = 125;
        app.update();

        // Before Apply, live UserSettings has not changed yet.
        assert_eq!(
            app.world().resource::<UserSettings>().display.window_mode,
            WindowModeSetting::Windowed
        );

        app.world_mut()
            .write_message(MenuAction::Settings(SettingsMenuAction::Apply));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<UserSettings>().display.window_mode,
            WindowModeSetting::Borderless
        );
        assert!((app.world().resource::<CameraTuning>().pan_speed_mult - 2.0).abs() < f32::EPSILON);
        let persisted = UserSettings::load_or_default(&dirs.settings_file());
        assert_eq!(persisted.display.window_mode, WindowModeSetting::Borderless);
        assert_eq!(persisted.controls.pan_speed_percent, 200);
    }

    #[test]
    fn back_discards_draft_and_reset_loads_defaults_into_widgets() {
        let temp = TempDirGuard::new("reset_back");
        let (mut app, _dirs) = build_settings_test_app(temp.path());

        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Settings));
        app.update();
        app.update();

        // Mutate draft & widget state, then press Back -> live settings remain default.
        app.world_mut()
            .resource_mut::<SettingsDraft>()
            .settings
            .display
            .vsync = false;
        app.world_mut()
            .write_message(MenuAction::Settings(SettingsMenuAction::Back));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Home
        );
        assert!(app.world().resource::<UserSettings>().display.vsync);

        // Re-open Settings, set a non-default toggle/stepper, then ResetDefaults -> widgets reset.
        app.world_mut()
            .write_message(MenuAction::OpenScreen(MenuScreen::Settings));
        app.update();
        app.update();

        for mut toggle in app
            .world_mut()
            .query::<&mut ToggleControl>()
            .iter_mut(app.world_mut())
        {
            if toggle.id == ID_VSYNC {
                toggle.value = false;
            }
        }
        for mut stepper in app
            .world_mut()
            .query::<&mut StepperControl>()
            .iter_mut(app.world_mut())
        {
            if stepper.id == ID_PAN_SPEED {
                stepper.value = 300;
            }
        }
        app.update();
        assert!(
            !app.world()
                .resource::<SettingsDraft>()
                .settings
                .display
                .vsync
        );

        app.world_mut()
            .write_message(MenuAction::Settings(SettingsMenuAction::ResetDefaults));
        app.update();

        assert_eq!(
            app.world().resource::<SettingsDraft>().settings,
            UserSettings::default()
        );
        let vsync_toggle = app
            .world_mut()
            .query::<&ToggleControl>()
            .iter(app.world())
            .find(|t| t.id == ID_VSYNC)
            .expect("vsync toggle exists");
        assert!(vsync_toggle.value);
        let pan_stepper = app
            .world_mut()
            .query::<&StepperControl>()
            .iter(app.world())
            .find(|s| s.id == ID_PAN_SPEED)
            .expect("pan stepper exists");
        assert_eq!(pan_stepper.value, 100);
    }
}
