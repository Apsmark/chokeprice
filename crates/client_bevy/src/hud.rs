// SPDX-License-Identifier: MPL-2.0
//! Top-bar economy/tool HUD with error toasts and bottom-left tile inspector.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use sim_core::{BuildingKind, MILLI_UNIT, RulesetConfig, TilePos as SimTilePos};

use crate::input::SelectedTool;
use crate::map::HoveredTile;
use crate::net::{NetSessionState, SyncStatus};
use crate::sim::{HudToast, LocalSimWorld, ToastKind};
use crate::state::{AppState, InGameEnterSet};

/// Marker component for the top-bar HUD container.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct TopBarRoot;

/// Marker component for the live credits & credits/sec readout.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct TopBarCreditsText;

/// Marker component for the active building tool readout.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct TopBarToolText;

/// Marker component for the top-right multiplayer peer roster and lockstep sync badge.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct TopBarNetStatusText;

/// Marker component for the brief command-error toast container.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ToastRoot;

/// Marker component for the error toast text node.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ToastText;

/// Marker component for the bottom-left tile inspector container.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct StatusBarRoot;

/// Marker component for the dynamic coordinate/terrain/building text node.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct StatusBarText;

/// Plugin managing the Session 3 top-bar HUD, error toast, and bottom-left status bar.
pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<TopBarRoot>()
            .register_type::<TopBarCreditsText>()
            .register_type::<TopBarToolText>()
            .register_type::<TopBarNetStatusText>()
            .register_type::<ToastRoot>()
            .register_type::<ToastText>()
            .register_type::<StatusBarRoot>()
            .register_type::<StatusBarText>()
            .add_systems(
                OnEnter(AppState::InGame),
                spawn_hud.in_set(InGameEnterSet::SpawnView),
            )
            .add_systems(
                Update,
                (
                    update_top_bar_credits,
                    update_top_bar_tool,
                    update_top_bar_net_status,
                    update_error_toast,
                    update_status_bar,
                )
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

fn spawn_hud(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    selected: Res<SelectedTool>,
    session: Option<Res<NetSessionState>>,
    toast: Res<HudToast>,
) {
    let treasury = sim.world().treasury();
    let initial_credits = format_credits_banner(
        treasury.credits_milli,
        treasury.credits_per_sec_milli,
        &sim.world().profile().name,
    );
    let initial_tool = format_tool_banner(selected.0, sim.world().ruleset());
    let (initial_net_text, initial_net_color) = format_net_status(session.as_deref());
    let (initial_toast_vis, initial_toast_text, toast_bg, toast_border, toast_text_color) =
        toast_appearance(&toast);

    // Top-bar HUD: Planet name + Credits, active building tool, and top-right Peer/Sync status.
    commands.spawn((
        Name::new("TopBarHud"),
        TopBarRoot,
        DespawnOnExit(AppState::InGame),
        Hovered::default(),
        Node {
            position_type: PositionType::Absolute,
            top: px(12.0),
            left: px(16.0),
            right: px(16.0),
            padding: UiRect::axes(px(16.0), px(10.0)),
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(6.0))),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: px(16.0),
            ..default()
        },
        BackgroundColor(Color::srgba(0.06, 0.05, 0.06, 0.90)),
        BorderColor::all(Color::srgba(0.80, 0.48, 0.30, 0.88)),
        children![
            (
                Name::new("TopBarCreditsText"),
                TopBarCreditsText,
                Text::new(initial_credits),
                TextFont {
                    font: FontSource::default(),
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.98, 0.90, 0.72)),
            ),
            (
                Name::new("TopBarToolText"),
                TopBarToolText,
                Text::new(initial_tool),
                TextFont {
                    font: FontSource::default(),
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::srgb(0.86, 0.92, 0.96)),
            ),
            (
                Name::new("TopBarNetStatusText"),
                TopBarNetStatusText,
                Text::new(initial_net_text),
                TextFont {
                    font: FontSource::default(),
                    font_size: FontSize::Px(13.5),
                    ..default()
                },
                TextColor(initial_net_color),
            ),
        ],
    ));

    // Brief error/info toast anchored just below the top bar (hidden until triggered).
    commands.spawn((
        Name::new("ErrorToast"),
        ToastRoot,
        DespawnOnExit(AppState::InGame),
        initial_toast_vis,
        Node {
            position_type: PositionType::Absolute,
            top: px(60.0),
            left: px(16.0),
            padding: UiRect::axes(px(14.0), px(7.0)),
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(6.0))),
            ..default()
        },
        BackgroundColor(toast_bg),
        BorderColor::all(toast_border),
        children![(
            Name::new("ErrorToastText"),
            ToastText,
            Text::new(initial_toast_text),
            TextFont {
                font: FontSource::default(),
                font_size: FontSize::Px(14.0),
                ..default()
            },
            TextColor(toast_text_color),
        )],
    ));

    // Bottom-left tile & structure inspector bar.
    commands.spawn((
        Name::new("StatusBar"),
        StatusBarRoot,
        DespawnOnExit(AppState::InGame),
        Hovered::default(),
        Node {
            position_type: PositionType::Absolute,
            left: px(16.0),
            bottom: px(16.0),
            padding: UiRect::axes(px(14.0), px(8.0)),
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(6.0))),
            ..default()
        },
        BackgroundColor(Color::srgba(0.06, 0.05, 0.06, 0.88)),
        BorderColor::all(Color::srgba(0.75, 0.45, 0.30, 0.85)),
        children![(
            Name::new("StatusBarText"),
            StatusBarText,
            Text::new("Tile (--, --) | Off Map"),
            TextFont {
                font: FontSource::default(),
                font_size: FontSize::Px(15.0),
                ..default()
            },
            TextColor(Color::srgb(0.95, 0.90, 0.84)),
        )],
    ));
}

fn update_top_bar_credits(
    sim: Res<LocalSimWorld>,
    mut text_q: Query<&mut Text, With<TopBarCreditsText>>,
) {
    if !sim.is_changed() {
        return;
    }

    let Ok(mut text) = text_q.single_mut() else {
        return;
    };

    let treasury = sim.world().treasury();
    **text = format_credits_banner(
        treasury.credits_milli,
        treasury.credits_per_sec_milli,
        &sim.world().profile().name,
    );
}

fn update_top_bar_tool(
    selected: Res<SelectedTool>,
    sim: Res<LocalSimWorld>,
    mut text_q: Query<&mut Text, With<TopBarToolText>>,
) {
    if !selected.is_changed() && !sim.is_changed() {
        return;
    }

    let Ok(mut text) = text_q.single_mut() else {
        return;
    };

    **text = format_tool_banner(selected.0, sim.world().ruleset());
}

fn update_top_bar_net_status(
    session: Option<Res<NetSessionState>>,
    mut text_q: Query<(&mut Text, &mut TextColor), With<TopBarNetStatusText>>,
) {
    let Some(session) = session else {
        return;
    };
    if !session.is_changed() {
        return;
    }

    let Ok((mut text, mut color)) = text_q.single_mut() else {
        return;
    };

    let (next_text, next_color) = format_net_status(Some(&session));
    **text = next_text;
    color.0 = next_color;
}

fn toast_appearance(toast: &HudToast) -> (Visibility, String, Color, Color, Color) {
    let (prefix, bg, border, text_color) = match toast.kind {
        ToastKind::Error => (
            "!",
            Color::srgba(0.24, 0.06, 0.06, 0.92),
            Color::srgba(0.95, 0.35, 0.28, 0.95),
            Color::srgb(1.0, 0.82, 0.78),
        ),
        ToastKind::Warning => (
            "!",
            Color::srgba(0.24, 0.16, 0.05, 0.94),
            Color::srgba(0.98, 0.74, 0.28, 0.95),
            Color::srgb(1.0, 0.92, 0.72),
        ),
        ToastKind::Info => (
            ">",
            Color::srgba(0.06, 0.16, 0.10, 0.92),
            Color::srgba(0.45, 0.96, 0.58, 0.92),
            Color::srgb(0.84, 0.98, 0.88),
        ),
    };
    match &toast.message {
        Some(msg) => (
            Visibility::Visible,
            format!("{prefix} {msg}"),
            bg,
            border,
            text_color,
        ),
        None => (Visibility::Hidden, String::new(), bg, border, text_color),
    }
}

fn update_error_toast(
    toast: Res<HudToast>,
    mut root_q: Query<(&mut Visibility, &mut BackgroundColor, &mut BorderColor), With<ToastRoot>>,
    mut text_q: Query<(&mut Text, &mut TextColor), With<ToastText>>,
) {
    if !toast.is_changed() {
        return;
    }

    let (vis_val, label, bg_val, border_val, color_val) = toast_appearance(&toast);

    if let Ok((mut vis, mut bg, mut border)) = root_q.single_mut() {
        *vis = vis_val;
        bg.0 = bg_val;
        border.set_all(border_val);
    }

    if let Ok((mut text, mut text_color)) = text_q.single_mut() {
        **text = label;
        text_color.0 = color_val;
    }
}

fn update_status_bar(
    hovered: Res<HoveredTile>,
    sim: Res<LocalSimWorld>,
    mut text_q: Query<&mut Text, With<StatusBarText>>,
) {
    if !hovered.is_changed() && !sim.is_changed() {
        return;
    }

    let Ok(mut text) = text_q.single_mut() else {
        return;
    };

    **text = match hovered.0 {
        Some(pos) => {
            let sim_pos = SimTilePos::new(pos.x, pos.y);
            let terrain_label = sim
                .world()
                .terrain()
                .get(sim_pos)
                .map_or("Unknown", sim_core::Terrain::display_name);

            if let Some(building) = sim.world().building_at(sim_pos) {
                let status = match building.stall {
                    Some(reason) => format!("STALLED: {}", reason.display_name()),
                    None => "Active".to_owned(),
                };
                format!(
                    "Tile ({:02}, {:02}) | {terrain_label} | {} ({status})",
                    pos.x,
                    pos.y,
                    building.kind.display_name()
                )
            } else {
                format!("Tile ({:02}, {:02}) | {terrain_label}", pos.x, pos.y)
            }
        }
        None => "Tile (--, --) | Off Map".to_owned(),
    };
}

fn format_credits_banner(credits_milli: i64, cps_milli: i64, planet_name: &str) -> String {
    let credits = format_milli(credits_milli, false);
    let cps = format_milli(cps_milli, true);
    format!("{planet_name}  |  Credits: {credits}  |  {cps} cr/s")
}

fn format_tool_banner(tool: BuildingKind, ruleset: &RulesetConfig) -> String {
    let (key, glyph) = match tool {
        BuildingKind::Extractor => ('1', '#'),
        BuildingKind::Conduit => ('2', '='),
        BuildingKind::Processor => ('3', '^'),
        BuildingKind::ExportHub => ('4', '$'),
    };
    let cost_whole = ruleset.build_cost_milli(tool) / MILLI_UNIT;
    format!(
        "Tool: [{key}] {} ({glyph}) {cost_whole} cr   |   1-4  LMB  RMB",
        tool.display_name()
    )
}

fn format_net_status(session: Option<&NetSessionState>) -> (String, Color) {
    let Some(session) = session else {
        return ("Mode: SOLO".to_owned(), Color::srgb(0.72, 0.78, 0.84));
    };

    let peer_list = if session.peers.is_empty() {
        "--".to_owned()
    } else {
        session
            .peers
            .iter()
            .map(|peer| {
                if Some(peer.player_id) == session.local_player_id {
                    format!("{}*", peer.name)
                } else {
                    peer.name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    match session.sync_status {
        SyncStatus::Solo => ("Mode: SOLO".to_owned(), Color::srgb(0.72, 0.78, 0.84)),
        SyncStatus::Connecting => (
            format!("Peers: {peer_list}  |  CONNECTING"),
            Color::srgb(0.98, 0.78, 0.38),
        ),
        SyncStatus::SyncOk { .. } => (
            format!("Peers: {peer_list}  |  SYNC OK"),
            Color::srgb(0.45, 0.96, 0.58),
        ),
        SyncStatus::Desync { tick, .. } => (
            format!("Peers: {peer_list}  |  DESYNC @ t{}", tick.0),
            Color::srgb(1.0, 0.36, 0.32),
        ),
    }
}

/// Format an integer milli-unit amount with thousand separators and `.000` decimals.
pub(crate) fn format_milli(value_milli: i64, show_plus: bool) -> String {
    let sign = if value_milli < 0 {
        "-"
    } else if show_plus {
        "+"
    } else {
        ""
    };
    let abs = value_milli.unsigned_abs();
    let whole = abs / (MILLI_UNIT as u64);
    let frac = abs % (MILLI_UNIT as u64);

    let whole_digits = whole.to_string();
    let mut grouped = String::with_capacity(whole_digits.len() + whole_digits.len() / 3);
    for (i, ch) in whole_digits.chars().enumerate() {
        let remaining = whole_digits.len() - i;
        if i > 0 && remaining.is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }

    format!("{sign}{grouped}.{frac:03}")
}

#[cfg(test)]
mod tests {
    use super::format_milli;

    #[test]
    fn formats_milli_units_cleanly() {
        assert_eq!(format_milli(2_000_000, false), "2,000.000");
        assert_eq!(format_milli(13_500, true), "+13.500");
        assert_eq!(format_milli(0, true), "+0.000");
        assert_eq!(format_milli(-5_250, true), "-5.250");
    }
}
