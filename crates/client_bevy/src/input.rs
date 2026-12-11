// SPDX-License-Identifier: MPL-2.0
//! Building selection hotkeys (`1`–`4`), click placement, conduit drag-paint, and right-click demolish.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use sim_core::{BuildingKind, PlayerCommand, TilePos as SimTilePos};

use crate::map::{HoveredTile, update_hovered_tile};
use crate::save_io::WorldReloaded;
use crate::sim::PendingCommands;
use crate::state::{AppState, PlayState};

/// Currently selected construction tool bound to hotkeys `1`–`4`.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedTool(pub BuildingKind);

impl Default for SelectedTool {
    fn default() -> Self {
        Self(BuildingKind::Extractor)
    }
}

/// Tracks active left-drag painting state when `SelectedTool` is `BuildingKind::Conduit`.
#[derive(Resource, Default)]
struct ConduitDragState {
    active: bool,
    last_tile: Option<SimTilePos>,
}

/// System set containing all player construction input systems.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputSystems;

/// Plugin translating keyboard/mouse input into typed `PlayerCommand` entries.
pub struct InputPlugin;

impl Plugin for InputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SelectedTool>()
            .init_resource::<ConduitDragState>()
            .add_systems(
                Update,
                (handle_tool_hotkeys, handle_build_mouse_input)
                    .chain()
                    .in_set(InputSystems)
                    .after(update_hovered_tile)
                    .run_if(in_state(AppState::InGame).and_then(in_state(PlayState::Running))),
            )
            .add_systems(OnEnter(PlayState::Paused), clear_conduit_drag)
            .add_systems(
                Update,
                clear_conduit_drag.run_if(on_message::<WorldReloaded>),
            )
            .add_systems(OnExit(AppState::InGame), cleanup_input_on_exit);
    }
}

fn clear_conduit_drag(mut drag: ResMut<ConduitDragState>) {
    drag.active = false;
    drag.last_tile = None;
}

fn cleanup_input_on_exit(mut drag: ResMut<ConduitDragState>, mut selected: ResMut<SelectedTool>) {
    drag.active = false;
    drag.last_tile = None;
    *selected = SelectedTool::default();
}

fn handle_tool_hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    mut selected: ResMut<SelectedTool>,
    mut drag: ResMut<ConduitDragState>,
) {
    let next = if keys.just_pressed(KeyCode::Digit1) || keys.just_pressed(KeyCode::Numpad1) {
        Some(BuildingKind::Extractor)
    } else if keys.just_pressed(KeyCode::Digit2) || keys.just_pressed(KeyCode::Numpad2) {
        Some(BuildingKind::Conduit)
    } else if keys.just_pressed(KeyCode::Digit3) || keys.just_pressed(KeyCode::Numpad3) {
        Some(BuildingKind::Processor)
    } else if keys.just_pressed(KeyCode::Digit4) || keys.just_pressed(KeyCode::Numpad4) {
        Some(BuildingKind::ExportHub)
    } else {
        None
    };

    if let Some(kind) = next
        && selected.0 != kind
    {
        selected.0 = kind;
        if kind != BuildingKind::Conduit {
            drag.active = false;
            drag.last_tile = None;
        }
    }
}

fn handle_build_mouse_input(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    hovered: Res<HoveredTile>,
    selected: Res<SelectedTool>,
    ui_hovered: Query<&Hovered, With<Node>>,
    mut drag: ResMut<ConduitDragState>,
    mut pending: ResMut<PendingCommands>,
) {
    let pointer_over_ui = ui_hovered.iter().any(Hovered::get);

    if !mouse_buttons.pressed(MouseButton::Left) || selected.0 != BuildingKind::Conduit {
        drag.active = false;
        drag.last_tile = None;
    }

    if pointer_over_ui {
        return;
    }

    let hovered_sim = hovered.0.map(|pos| SimTilePos::new(pos.x, pos.y));

    if mouse_buttons.just_pressed(MouseButton::Left)
        && let Some(pos) = hovered_sim
    {
        pending.push(
            PlayerCommand::PlaceBuilding {
                pos,
                kind: selected.0,
            },
            false,
        );
        if selected.0 == BuildingKind::Conduit {
            drag.active = true;
            drag.last_tile = Some(pos);
        }
    } else if mouse_buttons.pressed(MouseButton::Left)
        && selected.0 == BuildingKind::Conduit
        && drag.active
        && let Some(current) = hovered_sim
        && drag.last_tile != Some(current)
    {
        if let Some(prev) = drag.last_tile {
            for step in orthogonal_path_steps(prev, current) {
                pending.push(
                    PlayerCommand::PlaceBuilding {
                        pos: step,
                        kind: BuildingKind::Conduit,
                    },
                    true,
                );
            }
        } else {
            pending.push(
                PlayerCommand::PlaceBuilding {
                    pos: current,
                    kind: BuildingKind::Conduit,
                },
                true,
            );
        }
        drag.last_tile = Some(current);
    }

    if mouse_buttons.just_pressed(MouseButton::Right)
        && let Some(pos) = hovered_sim
    {
        pending.push(PlayerCommand::DemolishBuilding { pos }, false);
    }
}

/// Produce an unbroken 4-connected tile path from `from` (exclusive) to `to` (inclusive)
/// so rapid mouse drag-painting never skips intermediate conduit tiles.
fn orthogonal_path_steps(from: SimTilePos, to: SimTilePos) -> Vec<SimTilePos> {
    let mut steps = Vec::new();
    let mut x = from.x;
    let mut y = from.y;

    while x != to.x {
        if x < to.x {
            x += 1;
        } else {
            x -= 1;
        }
        steps.push(SimTilePos::new(x, y));
    }

    while y != to.y {
        if y < to.y {
            y += 1;
        } else {
            y -= 1;
        }
        steps.push(SimTilePos::new(x, y));
    }

    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orthogonal_drag_path_is_four_connected_without_gaps() {
        let from = SimTilePos::new(10, 10);
        let to = SimTilePos::new(13, 8);
        let steps = orthogonal_path_steps(from, to);
        assert_eq!(
            steps,
            vec![
                SimTilePos::new(11, 10),
                SimTilePos::new(12, 10),
                SimTilePos::new(13, 10),
                SimTilePos::new(13, 9),
                SimTilePos::new(13, 8),
            ]
        );
    }
}
