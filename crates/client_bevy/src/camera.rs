// SPDX-License-Identifier: MPL-2.0
//! Smooth 2D orthographic camera controls for the isometric Mars viewport.

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy_ecs_tilemap::prelude::TilePos;

use crate::map::{map_size_from_world, tile_center_world};
use crate::sim::LocalSimWorld;
use crate::state::{AppState, InGameEnterSet, PlayState};

/// Startup orthographic zoom scale (`1.0` maps 64x32 tiles 1:1 to screen pixels).
pub const DEFAULT_ZOOM_SCALE: f32 = 1.0;
/// Closest allowed zoom scale (2x magnified).
pub const MIN_ZOOM_SCALE: f32 = 0.5;
/// Farthest allowed zoom scale (fits the full 64x64 Mars diamond in view).
pub const MAX_ZOOM_SCALE: f32 = 3.5;
/// Base keyboard pan speed in world units per second at `1.0` zoom.
const KEYBOARD_PAN_SPEED: f32 = 520.0;
/// Exponential smoothing speed for camera pan and zoom transitions.
const CAMERA_SMOOTH_LAMBDA: f32 = 14.0;
/// Zoom multiplier per scroll wheel line notch.
const ZOOM_STEP_FACTOR: f32 = 0.88;
/// Pixel-delta divisor to normalize trackpad / pixel scroll units to lines.
const PIXEL_SCROLL_DIVISOR: f32 = 50.0;

/// Marker component for the primary 2D isometric camera (`MainCamera`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MainCamera;

/// Smooth pan and zoom targets for `MainCamera`.
#[derive(Component, Reflect, Debug)]
#[reflect(Component)]
pub struct CameraController {
    pub target_translation: Vec2,
    pub target_scale: f32,
}

impl CameraController {
    pub fn new(initial_pos: Vec2, initial_scale: f32) -> Self {
        Self {
            target_translation: initial_pos,
            target_scale: initial_scale.clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE),
        }
    }
}

/// Plugin spawning and driving `MainCamera`.
pub struct CameraControlsPlugin;

impl Plugin for CameraControlsPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<MainCamera>()
            .register_type::<CameraController>()
            .add_systems(Startup, spawn_camera)
            .add_systems(
                OnEnter(AppState::InGame),
                recenter_camera_on_enter.in_set(InGameEnterSet::SpawnView),
            )
            .add_systems(
                Update,
                camera_controls
                    .run_if(in_state(AppState::InGame).and_then(in_state(PlayState::Running))),
            );
    }
}

fn centered_camera_pos(sim: &LocalSimWorld) -> Vec2 {
    let size = map_size_from_world(sim);
    let start_tile = TilePos {
        x: size.x / 2,
        y: size.y / 2,
    };
    tile_center_world(start_tile, size)
}

fn spawn_camera(mut commands: Commands, sim: Res<LocalSimWorld>) {
    let start_pos = centered_camera_pos(&sim);

    commands.spawn((
        Name::new("MainCamera"),
        MainCamera,
        Camera2d,
        Transform::from_xyz(start_pos.x, start_pos.y, 0.0),
        CameraController::new(start_pos, DEFAULT_ZOOM_SCALE),
    ));
}

fn recenter_camera_on_enter(
    sim: Res<LocalSimWorld>,
    mut camera_q: Query<(&mut Transform, &mut Projection, &mut CameraController), With<MainCamera>>,
) {
    let Ok((mut transform, mut projection, mut controller)) = camera_q.single_mut() else {
        return;
    };
    let start_pos = centered_camera_pos(&sim);
    transform.translation.x = start_pos.x;
    transform.translation.y = start_pos.y;
    if let Projection::Orthographic(ortho) = &mut *projection {
        ortho.scale = DEFAULT_ZOOM_SCALE;
    }
    *controller = CameraController::new(start_pos, DEFAULT_ZOOM_SCALE);
}

pub fn camera_controls(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    mouse_scroll: Res<AccumulatedMouseScroll>,
    mut camera_q: Query<(&mut Transform, &mut Projection, &mut CameraController), With<MainCamera>>,
) {
    let Ok((mut transform, mut projection, mut controller)) = camera_q.single_mut() else {
        return;
    };

    let Projection::Orthographic(ortho) = &mut *projection else {
        return;
    };

    let dt = time.delta_secs();

    // Keyboard pan: WASD and Arrow keys.
    let mut pan_dir = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        pan_dir.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        pan_dir.x += 1.0;
    }
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        pan_dir.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        pan_dir.y -= 1.0;
    }
    if pan_dir != Vec2::ZERO {
        controller.target_translation +=
            pan_dir.normalize() * KEYBOARD_PAN_SPEED * ortho.scale * dt;
    }

    // Middle-mouse drag pan: direct 1:1 grab feel locked to the dragged point.
    if mouse_buttons.pressed(MouseButton::Middle) && mouse_motion.delta != Vec2::ZERO {
        let drag_world = Vec2::new(-mouse_motion.delta.x, mouse_motion.delta.y) * ortho.scale;
        controller.target_translation += drag_world;
        transform.translation.x += drag_world.x;
        transform.translation.y += drag_world.y;
    }

    // Scroll wheel zoom, normalized across line and pixel scroll devices.
    if mouse_scroll.delta.y != 0.0 {
        let lines = match mouse_scroll.unit {
            MouseScrollUnit::Line => mouse_scroll.delta.y,
            MouseScrollUnit::Pixel => mouse_scroll.delta.y / PIXEL_SCROLL_DIVISOR,
        };
        controller.target_scale = (controller.target_scale * ZOOM_STEP_FACTOR.powf(lines))
            .clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
    }

    // Frame-rate-independent exponential smoothing while preserving camera Z.
    let smooth = 1.0 - (-CAMERA_SMOOTH_LAMBDA * dt).exp();
    let current_xy = transform.translation.truncate();
    let next_xy = current_xy.lerp(controller.target_translation, smooth);
    transform.translation.x = next_xy.x;
    transform.translation.y = next_xy.y;

    ortho.scale = ortho.scale.lerp(controller.target_scale, smooth);
}
