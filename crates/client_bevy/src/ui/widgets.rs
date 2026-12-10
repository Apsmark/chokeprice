// SPDX-License-Identifier: MPL-2.0
//! Reusable pure-ECS UI widgets, picking observers, and keyboard text-field handling.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::picking::Pickable;
use bevy::picking::events::{PointerClick, PointerOut, PointerOver};
use bevy::picking::hover::Hovered;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;

use crate::ui::{MenuAction, UiKeyboardSet, UiSyncSet, UiTheme};

/// Marker attached to every top-level menu or pause overlay root entity for lifecycle tracking.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MenuUiNode;

/// Clickable menu button dispatching a typed [`MenuAction`] via buffered `MessageWriter`.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct MenuButton {
    pub action: MenuAction,
    pub disabled: bool,
}

/// Highlight state for selectable list buttons (e.g. planet cards in New Game).
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub struct ButtonSelected(pub bool);

/// Marker for panel/backdrop containers that clear [`FocusedField`] on unhandled primary clicks.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct FocusClearBackdrop;

/// Character whitelist applied to a [`TextField`] during typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect, Default)]
pub enum InputFilter {
    #[default]
    AnyPrintable,
    DigitsOnly,
    AsciiIdent,
    HostPort,
}

impl InputFilter {
    /// Return `true` when `ch` is permitted by this filter.
    pub fn accepts(self, ch: char) -> bool {
        match self {
            Self::AnyPrintable => !ch.is_control(),
            Self::DigitsOnly => ch.is_ascii_digit(),
            Self::AsciiIdent => ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ' '),
            Self::HostPort => {
                ch.is_ascii_alphanumeric() || matches!(ch, '.' | ':' | '-' | '[' | ']')
            }
        }
    }
}

/// Pure-ECS editable text input component driven by [`FocusedField`] and [`KeyboardInput`].
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct TextField {
    pub id: &'static str,
    pub value: String,
    pub placeholder: String,
    pub max_len: usize,
    pub filter: InputFilter,
}

/// Child text node displaying a [`TextField`]'s current value or placeholder.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct TextFieldValueText(pub &'static str);

/// Identifier of the currently focused [`TextField`], if any.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusedField(pub Option<&'static str>);

/// Frame-scoped flag set when `Esc` is consumed to unfocus a [`TextField`].
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiEscIntercepted(pub bool);

/// Reusable boolean toggle control component for menus and upcoming Settings panels.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct ToggleControl {
    pub id: &'static str,
    pub value: bool,
    pub disabled: bool,
}

/// Child text node displaying `[ON]` / `[OFF]` for a [`ToggleControl`].
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct ToggleValueText(pub &'static str);

/// Reusable integer stepper control (`-` / value / `+`) for menus and settings.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct StepperControl {
    pub id: &'static str,
    pub value: i64,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub disabled: bool,
}

/// Increment/decrement button targeting a [`StepperControl`] by `target_id`.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct StepperDeltaButton {
    pub target_id: &'static str,
    pub delta_sign: i8,
}

/// Child text node displaying a [`StepperControl`]'s numeric value.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct StepperValueText(pub &'static str);

type TextFieldNodeFilter = (
    Without<MenuButton>,
    Without<ToggleControl>,
    Without<StepperControl>,
    Without<StepperDeltaButton>,
);
type TextFieldTextFilter = (
    With<TextFieldValueText>,
    Without<ToggleValueText>,
    Without<StepperValueText>,
);
type ToggleTextFilter = (
    With<ToggleValueText>,
    Without<TextFieldValueText>,
    Without<StepperValueText>,
);
type StepperTextFilter = (
    With<StepperValueText>,
    Without<TextFieldValueText>,
    Without<ToggleValueText>,
);

/// Register widget reflection, focus resources, picking observers, and update systems.
pub(crate) fn register_widget_plugin(app: &mut App) {
    app.register_type::<MenuUiNode>()
        .register_type::<MenuButton>()
        .register_type::<ButtonSelected>()
        .register_type::<FocusClearBackdrop>()
        .register_type::<TextField>()
        .register_type::<TextFieldValueText>()
        .register_type::<ToggleControl>()
        .register_type::<ToggleValueText>()
        .register_type::<StepperControl>()
        .register_type::<StepperDeltaButton>()
        .register_type::<StepperValueText>()
        .init_resource::<FocusedField>()
        .init_resource::<UiEscIntercepted>()
        .add_observer(on_menu_button_over)
        .add_observer(on_menu_button_out)
        .add_observer(on_menu_button_click)
        .add_observer(on_text_field_click)
        .add_observer(on_toggle_click)
        .add_observer(on_stepper_delta_click)
        .add_observer(on_focus_clear_click)
        .add_systems(
            Update,
            (clear_esc_intercepted, handle_text_field_keyboard)
                .chain()
                .in_set(UiKeyboardSet::TextInput),
        )
        .add_systems(
            Update,
            (
                sync_selected_menu_buttons,
                sync_text_field_visuals,
                sync_toggle_visuals,
                sync_stepper_visuals,
            )
                .chain()
                .in_set(UiSyncSet::WidgetAppearance),
        );
}

/// Append permitted characters from `incoming` into `buffer` without exceeding `max_len` chars.
pub fn apply_text_str(
    buffer: &mut String,
    incoming: &str,
    max_len: usize,
    filter: InputFilter,
) -> bool {
    let mut changed = false;
    let mut current_len = buffer.chars().count();
    for ch in incoming.chars() {
        if current_len >= max_len {
            break;
        }
        if filter.accepts(ch) {
            buffer.push(ch);
            current_len += 1;
            changed = true;
        }
    }
    changed
}

/// Remove the last character from `buffer`, returning `true` if a character was removed.
pub fn apply_text_backspace(buffer: &mut String) -> bool {
    buffer.pop().is_some()
}

pub(crate) fn button_colors(
    disabled: bool,
    selected: bool,
    theme: &UiTheme,
) -> (Color, Color, Color) {
    if disabled {
        (
            theme.button_disabled_bg.to_color(),
            theme.button_disabled_border.to_color(),
            theme.text_disabled.to_color(),
        )
    } else if selected {
        (
            theme.card_selected_bg.to_color(),
            theme.card_selected_border.to_color(),
            theme.text_title.to_color(),
        )
    } else {
        (
            theme.button_bg.to_color(),
            theme.button_border.to_color(),
            theme.text_primary.to_color(),
        )
    }
}

/// Build a full-screen flex container centered horizontally and vertically.
pub(crate) fn screen_backdrop_bundle(
    name: &'static str,
    theme: &UiTheme,
    translucent_overlay: bool,
    overlay_z: Option<i32>,
) -> impl Bundle {
    let bg = if translucent_overlay {
        theme.backdrop_overlay.to_color()
    } else {
        Color::NONE
    };
    let z = overlay_z.map_or(GlobalZIndex(0), GlobalZIndex);

    (
        Name::new(name),
        MenuUiNode,
        FocusClearBackdrop,
        Hovered::default(),
        z,
        Node {
            position_type: PositionType::Absolute,
            top: px(0.0),
            left: px(0.0),
            width: percent(100),
            height: percent(100),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::all(px(24.0)),
            ..default()
        },
        BackgroundColor(bg),
    )
}

/// Build a Martian dark-slate card container matching `hud.rs` border and rounding polish.
pub(crate) fn panel_frame_bundle(
    name: &'static str,
    theme: &UiTheme,
    width_px: f32,
    row_gap_px: f32,
) -> impl Bundle {
    (
        Name::new(name),
        FocusClearBackdrop,
        Hovered::default(),
        Node {
            width: px(width_px),
            max_width: percent(96),
            padding: UiRect::all(px(theme.panel_padding_px)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            flex_direction: FlexDirection::Column,
            row_gap: px(row_gap_px),
            ..default()
        },
        BackgroundColor(theme.panel_bg.to_color()),
        BorderColor::all(theme.panel_border.to_color()),
    )
}

/// Build a reusable pure-ECS [`MenuButton`] with optional right-aligned status badge.
#[allow(clippy::too_many_arguments)]
pub(crate) fn menu_button_bundle(
    name: String,
    label: impl Into<String>,
    badge: Option<&str>,
    action: MenuAction,
    disabled: bool,
    selected: bool,
    width: Val,
    theme: &UiTheme,
) -> impl Bundle {
    let (bg, border, text_color) = button_colors(disabled, selected, theme);
    let badge_text = badge.unwrap_or("").to_owned();
    let badge_color = if disabled {
        theme.text_disabled.to_color()
    } else if selected {
        theme.accent_amber.to_color()
    } else {
        theme.text_muted.to_color()
    };

    (
        Name::new(name),
        MenuButton { action, disabled },
        ButtonSelected(selected),
        Node {
            width,
            height: px(theme.button_height_px),
            padding: UiRect::axes(px(14.0), px(8.0)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: px(12.0),
            ..default()
        },
        BackgroundColor(bg),
        BorderColor::all(border),
        children![
            (
                Text::new(label.into()),
                theme.text_font(theme.font_size_body_px),
                TextColor(text_color),
                Pickable::IGNORE,
            ),
            (
                Text::new(badge_text),
                theme.text_font(theme.font_size_small_px),
                TextColor(badge_color),
                Pickable::IGNORE,
            ),
        ],
    )
}

/// Build a single-line editable [`TextField`] styled with the active [`UiTheme`].
pub(crate) fn text_field_bundle(
    name: &'static str,
    field: TextField,
    width_px: f32,
    theme: &UiTheme,
) -> impl Bundle {
    let field_id = field.id;
    let (display_text, display_color) = if field.value.is_empty() {
        (field.placeholder.clone(), theme.text_muted.to_color())
    } else {
        (field.value.clone(), theme.text_primary.to_color())
    };

    (
        Name::new(name),
        field,
        Node {
            width: px(width_px),
            height: px(theme.button_height_px),
            padding: UiRect::axes(px(12.0), px(8.0)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            align_items: AlignItems::Center,
            overflow: Overflow::clip_x(),
            ..default()
        },
        BackgroundColor(theme.field_bg.to_color()),
        BorderColor::all(theme.field_border.to_color()),
        children![(
            TextFieldValueText(field_id),
            Text::new(display_text),
            theme.text_font(theme.font_size_body_px),
            TextColor(display_color),
            TextLayout::no_wrap(),
            Pickable::IGNORE,
        )],
    )
}

/// Build a reusable boolean [`ToggleControl`] row.
#[allow(dead_code)] // Reusable widget builder reserved for Phase 4-6 Settings/Lobby screens.
pub(crate) fn toggle_control_bundle(
    name: &'static str,
    label: impl Into<String>,
    control: ToggleControl,
    width_px: f32,
    theme: &UiTheme,
) -> impl Bundle {
    let (bg, border, text_color) = button_colors(control.disabled, control.value, theme);
    let state_label = if control.value { "[ON]" } else { "[OFF]" };
    let state_color = if control.disabled {
        theme.text_disabled.to_color()
    } else if control.value {
        theme.accent_ok.to_color()
    } else {
        theme.text_muted.to_color()
    };
    let control_id = control.id;

    (
        Name::new(name),
        control,
        Node {
            width: px(width_px),
            height: px(theme.button_height_px),
            padding: UiRect::axes(px(14.0), px(8.0)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(bg),
        BorderColor::all(border),
        children![
            (
                Text::new(label.into()),
                theme.text_font(theme.font_size_body_px),
                TextColor(text_color),
                Pickable::IGNORE,
            ),
            (
                ToggleValueText(control_id),
                Text::new(state_label),
                theme.text_font(theme.font_size_small_px),
                TextColor(state_color),
                Pickable::IGNORE,
            ),
        ],
    )
}

/// Build a reusable numeric [`StepperControl`] row with `-` and `+` buttons.
#[allow(dead_code)] // Reusable widget builder reserved for Phase 4-6 Settings/Lobby screens.
pub(crate) fn stepper_control_bundle(
    name: &'static str,
    label: impl Into<String>,
    control: StepperControl,
    width_px: f32,
    theme: &UiTheme,
) -> impl Bundle {
    let control_id = control.id;
    let initial_val = control.value.to_string();
    let (btn_bg, btn_border, btn_text) = button_colors(control.disabled, false, theme);

    (
        Name::new(name),
        control,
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
        children![
            (
                Text::new(label.into()),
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
                children![
                    (
                        StepperDeltaButton {
                            target_id: control_id,
                            delta_sign: -1,
                        },
                        Node {
                            width: px(28.0),
                            height: px(28.0),
                            border: UiRect::all(px(theme.border_width_px)),
                            border_radius: BorderRadius::all(CornerRadius::circular(px(4.0))),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(btn_bg),
                        BorderColor::all(btn_border),
                        children![(
                            Text::new("-"),
                            theme.text_font(theme.font_size_body_px),
                            TextColor(btn_text),
                            Pickable::IGNORE,
                        )],
                    ),
                    (
                        StepperValueText(control_id),
                        Text::new(initial_val),
                        theme.text_font(theme.font_size_body_px),
                        TextColor(theme.text_title.to_color()),
                        Pickable::IGNORE,
                    ),
                    (
                        StepperDeltaButton {
                            target_id: control_id,
                            delta_sign: 1,
                        },
                        Node {
                            width: px(28.0),
                            height: px(28.0),
                            border: UiRect::all(px(theme.border_width_px)),
                            border_radius: BorderRadius::all(CornerRadius::circular(px(4.0))),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(btn_bg),
                        BorderColor::all(btn_border),
                        children![(
                            Text::new("+"),
                            theme.text_font(theme.font_size_body_px),
                            TextColor(btn_text),
                            Pickable::IGNORE,
                        )],
                    ),
                ],
            ),
        ],
    )
}

fn on_menu_button_over(
    over: On<PointerOver>,
    mut buttons: Query<(&MenuButton, &mut BackgroundColor, &mut BorderColor)>,
    theme: Res<UiTheme>,
) {
    let Ok((button, mut bg, mut border)) = buttons.get_mut(over.entity) else {
        return;
    };
    if button.disabled {
        return;
    }
    bg.0 = theme.button_hover_bg.to_color();
    border.set_all(theme.button_hover_border.to_color());
}

fn on_menu_button_out(
    out: On<PointerOut>,
    mut buttons: Query<(
        &MenuButton,
        Option<&ButtonSelected>,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
    theme: Res<UiTheme>,
) {
    let Ok((button, selected, mut bg, mut border)) = buttons.get_mut(out.entity) else {
        return;
    };
    let is_selected = selected.is_some_and(|s| s.0);
    let (idle_bg, idle_border, _) = button_colors(button.disabled, is_selected, &theme);
    bg.0 = idle_bg;
    border.set_all(idle_border);
}

fn on_menu_button_click(
    mut click: On<PointerClick>,
    buttons: Query<&MenuButton>,
    mut writer: MessageWriter<MenuAction>,
    mut focused: ResMut<FocusedField>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let Ok(button) = buttons.get(click.entity) else {
        return;
    };
    click.propagate(false);
    focused.0 = None;
    if !button.disabled {
        writer.write(button.action.clone());
    }
}

fn on_text_field_click(
    mut click: On<PointerClick>,
    fields: Query<&TextField>,
    mut focused: ResMut<FocusedField>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let Ok(field) = fields.get(click.entity) else {
        return;
    };
    click.propagate(false);
    focused.0 = Some(field.id);
}

fn on_focus_clear_click(
    click: On<PointerClick>,
    clearers: Query<(), With<FocusClearBackdrop>>,
    mut focused: ResMut<FocusedField>,
) {
    if click.button == PointerButton::Primary && clearers.contains(click.entity) {
        focused.0 = None;
    }
}

fn on_toggle_click(
    mut click: On<PointerClick>,
    mut toggles: Query<&mut ToggleControl>,
    mut focused: ResMut<FocusedField>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let Ok(mut toggle) = toggles.get_mut(click.entity) else {
        return;
    };
    click.propagate(false);
    focused.0 = None;
    if !toggle.disabled {
        toggle.value = !toggle.value;
    }
}

fn on_stepper_delta_click(
    mut click: On<PointerClick>,
    buttons: Query<&StepperDeltaButton>,
    mut steppers: Query<&mut StepperControl>,
    mut focused: ResMut<FocusedField>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let Ok(btn) = buttons.get(click.entity) else {
        return;
    };
    click.propagate(false);
    focused.0 = None;
    for mut stepper in &mut steppers {
        if stepper.id == btn.target_id && !stepper.disabled {
            let delta = stepper.step.saturating_mul(i64::from(btn.delta_sign));
            stepper.value = stepper
                .value
                .saturating_add(delta)
                .clamp(stepper.min, stepper.max);
        }
    }
}

fn clear_esc_intercepted(mut esc_intercepted: ResMut<UiEscIntercepted>) {
    esc_intercepted.0 = false;
}

fn append_to_focused_field(fields: &mut Query<&mut TextField>, active_id: &'static str, raw: &str) {
    for mut field in fields.iter_mut() {
        if field.id == active_id {
            let max_len = field.max_len;
            let filter = field.filter;
            apply_text_str(&mut field.value, raw, max_len, filter);
        }
    }
}

fn handle_text_field_keyboard(
    mut key_events: MessageReader<KeyboardInput>,
    mut focused: ResMut<FocusedField>,
    mut esc_intercepted: ResMut<UiEscIntercepted>,
    mut fields: Query<&mut TextField>,
) {
    for event in key_events.read() {
        if !event.state.is_pressed() {
            continue;
        }
        let Some(active_id) = focused.0 else {
            continue;
        };

        match &event.logical_key {
            Key::Escape => {
                focused.0 = None;
                esc_intercepted.0 = true;
            }
            Key::Enter => {
                focused.0 = None;
            }
            Key::Backspace => {
                for mut field in &mut fields {
                    if field.id == active_id {
                        apply_text_backspace(&mut field.value);
                    }
                }
            }
            Key::Space => {
                let raw = event.text.as_deref().unwrap_or(" ");
                append_to_focused_field(&mut fields, active_id, raw);
            }
            Key::Character(ch_str) => {
                let raw = event.text.as_deref().unwrap_or(ch_str.as_str());
                append_to_focused_field(&mut fields, active_id, raw);
            }
            _ => {
                if let Some(raw) = event.text.as_deref() {
                    append_to_focused_field(&mut fields, active_id, raw);
                }
            }
        }
    }
}

fn sync_selected_menu_buttons(
    mut query: Query<
        (
            &MenuButton,
            &ButtonSelected,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        Changed<ButtonSelected>,
    >,
    theme: Res<UiTheme>,
) {
    for (button, selected, mut bg, mut border) in &mut query {
        let (next_bg, next_border, _) = button_colors(button.disabled, selected.0, &theme);
        bg.0 = next_bg;
        border.set_all(next_border);
    }
}

fn sync_text_field_visuals(
    focused: Res<FocusedField>,
    theme: Res<UiTheme>,
    changed_fields: Query<(), Changed<TextField>>,
    mut fields: Query<(&TextField, &mut BorderColor), TextFieldNodeFilter>,
    mut texts: Query<(&TextFieldValueText, &mut Text, &mut TextColor), TextFieldTextFilter>,
) {
    if !focused.is_changed() && changed_fields.is_empty() {
        return;
    }

    for (field, mut border) in &mut fields {
        let is_focused = focused.0 == Some(field.id);
        border.set_all(if is_focused {
            theme.field_focused_border.to_color()
        } else {
            theme.field_border.to_color()
        });

        for (label_id, mut text, mut color) in &mut texts {
            if label_id.0 != field.id {
                continue;
            }
            if field.value.is_empty() {
                if is_focused {
                    **text = "_".to_owned();
                    color.0 = theme.accent_amber.to_color();
                } else {
                    **text = field.placeholder.clone();
                    color.0 = theme.text_muted.to_color();
                }
            } else if is_focused {
                **text = format!("{}_", field.value);
                color.0 = theme.text_primary.to_color();
            } else {
                **text = field.value.clone();
                color.0 = theme.text_primary.to_color();
            }
        }
    }
}

type ToggleNodeFilter = (With<ToggleControl>, Without<MenuButton>, Without<TextField>);
type ToggleNodeItem<'w> = (
    &'w ToggleControl,
    &'w mut BackgroundColor,
    &'w mut BorderColor,
);

fn sync_toggle_visuals(
    theme: Res<UiTheme>,
    changed_toggles: Query<(), Changed<ToggleControl>>,
    mut toggles: Query<ToggleNodeItem<'_>, ToggleNodeFilter>,
    mut texts: Query<(&ToggleValueText, &mut Text, &mut TextColor), ToggleTextFilter>,
) {
    if changed_toggles.is_empty() {
        return;
    }

    for (toggle, mut bg, mut border) in &mut toggles {
        let (next_bg, next_border, _) = button_colors(toggle.disabled, toggle.value, &theme);
        bg.0 = next_bg;
        border.set_all(next_border);

        for (label_id, mut text, mut color) in &mut texts {
            if label_id.0 != toggle.id {
                continue;
            }
            **text = if toggle.value {
                "[ON]".to_owned()
            } else {
                "[OFF]".to_owned()
            };
            color.0 = if toggle.disabled {
                theme.text_disabled.to_color()
            } else if toggle.value {
                theme.accent_ok.to_color()
            } else {
                theme.text_muted.to_color()
            };
        }
    }
}

fn sync_stepper_visuals(
    theme: Res<UiTheme>,
    changed_steppers: Query<(), Changed<StepperControl>>,
    steppers: Query<&StepperControl>,
    mut texts: Query<(&StepperValueText, &mut Text, &mut TextColor), StepperTextFilter>,
) {
    if changed_steppers.is_empty() {
        return;
    }

    for stepper in &steppers {
        for (label_id, mut text, mut color) in &mut texts {
            if label_id.0 != stepper.id {
                continue;
            }
            **text = stepper.value.to_string();
            color.0 = if stepper.disabled {
                theme.text_disabled.to_color()
            } else {
                theme.text_title.to_color()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;

    use crate::ui::{UiKeyboardSet, UiSyncSet, UiSystemSet};

    #[test]
    fn digits_only_filter_accepts_ascii_digits_and_enforces_max_len() {
        let mut buf = String::new();
        let changed = apply_text_str(&mut buf, "12a3-456", 5, InputFilter::DigitsOnly);
        assert!(changed);
        assert_eq!(buf, "12345");

        // Full-width / non-ASCII digits must be rejected by DigitsOnly.
        assert!(!apply_text_str(
            &mut buf,
            "9\u{FF19}",
            5,
            InputFilter::DigitsOnly
        ));
        assert_eq!(buf, "12345");
    }

    #[test]
    fn ascii_ident_and_host_port_filters_reject_disallowed_chars_and_control_codes() {
        let mut ident = String::new();
        apply_text_str(&mut ident, "P1_Host-Alpha!\n", 16, InputFilter::AsciiIdent);
        assert_eq!(ident, "P1_Host-Alpha");

        let mut addr = String::new();
        apply_text_str(&mut addr, "127.0.0.1:5000/?\x00", 24, InputFilter::HostPort);
        assert_eq!(addr, "127.0.0.1:5000");

        let mut any = String::new();
        apply_text_str(
            &mut any,
            "Mars\tSector 7\x1B",
            20,
            InputFilter::AnyPrintable,
        );
        assert_eq!(any, "MarsSector 7");
    }

    #[test]
    fn backspace_pops_last_character_safely_on_empty_and_non_empty_buffers() {
        let mut buf = String::from("42");
        assert!(apply_text_backspace(&mut buf));
        assert_eq!(buf, "4");
        assert!(apply_text_backspace(&mut buf));
        assert_eq!(buf, "");
        assert!(!apply_text_backspace(&mut buf));
    }

    #[test]
    fn focused_text_field_processes_keyboard_input_and_intercepts_escape_before_screen_close() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .insert_resource(UiTheme::default())
            .add_message::<MenuAction>()
            .configure_sets(
                Update,
                (
                    UiSystemSet::KeyboardAndEscape,
                    UiSystemSet::DispatchActions,
                    UiSystemSet::SyncVisuals,
                )
                    .chain(),
            )
            .configure_sets(
                Update,
                (UiKeyboardSet::TextInput, UiKeyboardSet::EscapeHandlers)
                    .chain()
                    .in_set(UiSystemSet::KeyboardAndEscape),
            )
            .configure_sets(
                Update,
                (UiSyncSet::DomainState, UiSyncSet::WidgetAppearance)
                    .chain()
                    .in_set(UiSystemSet::SyncVisuals),
            );
        register_widget_plugin(&mut app);

        let theme = app.world().resource::<UiTheme>().clone();
        let field_entity = app
            .world_mut()
            .spawn(text_field_bundle(
                "SeedField",
                TextField {
                    id: "seed",
                    value: "9".to_owned(),
                    placeholder: "Seed".to_owned(),
                    max_len: 4,
                    filter: InputFilter::DigitsOnly,
                },
                180.0,
                &theme,
            ))
            .id();

        app.world_mut().resource_mut::<FocusedField>().0 = Some("seed");

        // Type '5' and 'x' (should filter 'x' and keep "95").
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Digit5,
            logical_key: Key::Character("5".into()),
            state: ButtonState::Pressed,
            text: Some("5".into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyX,
            logical_key: Key::Character("x".into()),
            state: ButtonState::Pressed,
            text: Some("x".into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();

        assert_eq!(
            app.world()
                .get::<TextField>(field_entity)
                .expect("field exists")
                .value,
            "95"
        );
        assert!(!app.world().resource::<UiEscIntercepted>().0);

        // Press Backspace -> "9".
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Backspace,
            logical_key: Key::Backspace,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(
            app.world()
                .get::<TextField>(field_entity)
                .expect("field exists")
                .value,
            "9"
        );

        // Press Escape -> unfocuses field and raises UiEscIntercepted for that frame.
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(app.world().resource::<FocusedField>().0, None);
        assert!(app.world().resource::<UiEscIntercepted>().0);

        // Next frame without Escape resets UiEscIntercepted cleanly.
        app.update();
        assert!(!app.world().resource::<UiEscIntercepted>().0);
    }
}
