// SPDX-License-Identifier: MPL-2.0
//! Minimal bottom-left status bar displaying hovered isometric tile coordinates and terrain.

use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::map::HoveredTile;
use crate::terrain::MarsTerrainMap;

/// Marker component for the bottom-left status bar container.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct StatusBarRoot;

/// Marker component for the dynamic coordinate/terrain text node.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct StatusBarText;

/// Plugin managing the minimal Session 2 bottom-left status bar.
pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<StatusBarRoot>()
            .register_type::<StatusBarText>()
            .add_systems(Startup, spawn_status_bar)
            .add_systems(Update, update_status_bar);
    }
}

fn spawn_status_bar(mut commands: Commands) {
    commands.spawn((
        Name::new("StatusBar"),
        StatusBarRoot,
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

fn update_status_bar(
    hovered: Res<HoveredTile>,
    terrain: Res<MarsTerrainMap>,
    mut text_q: Query<&mut Text, With<StatusBarText>>,
) {
    if !hovered.is_changed() {
        return;
    }

    let Ok(mut text) = text_q.single_mut() else {
        return;
    };

    **text = match hovered.0 {
        Some(pos) => {
            let label = terrain
                .get(pos.x, pos.y)
                .map_or("Unknown", crate::terrain::TerrainKind::display_name);
            format!("Tile ({:02}, {:02}) | {label}", pos.x, pos.y)
        }
        None => "Tile (--, --) | Off Map".to_owned(),
    };
}
