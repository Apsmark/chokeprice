// SPDX-License-Identifier: MPL-2.0
//! `AppState::Connecting` handshake status screen, Cancel/Esc abort, and live watchdog readout.

use bevy::picking::Pickable;
use bevy::prelude::*;
use lightyear::prelude::Client;
use lightyear::prelude::client::{Connected, Connecting};

use crate::net::{
    CONNECTING_TIMEOUT_SECS, ConnectingWatchdog, ConnectionFailureNotice, NetSessionState,
    SessionMode, abort_connecting_to_multiplayer,
};
use crate::sim::HudToast;
use crate::state::{ActiveSessionConfig, AppState, MenuScreen};
use crate::ui::widgets::{
    UiEscIntercepted, menu_button_bundle, panel_frame_bundle, screen_backdrop_bundle,
};
use crate::ui::{LobbyMenuAction, MenuAction, UiKeyboardSet, UiSyncSet, UiTheme};

/// Root marker for the `AppState::Connecting` handshake screen.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ConnectingScreenRoot;

/// Dynamic handshake status text inside [`ConnectingScreenRoot`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct ConnectingStatusText;

/// Register `AppState::Connecting` UI lifecycle, live status sync, and `Esc` cancellation.
pub(crate) fn register_connecting_plugin(app: &mut App) {
    app.register_type::<ConnectingScreenRoot>()
        .register_type::<ConnectingStatusText>()
        .add_systems(OnEnter(AppState::Connecting), spawn_connecting_screen)
        .add_systems(
            Update,
            handle_connecting_escape
                .in_set(UiKeyboardSet::EscapeHandlers)
                .run_if(in_state(AppState::Connecting)),
        )
        .add_systems(
            Update,
            sync_connecting_status
                .in_set(UiSyncSet::DomainState)
                .run_if(in_state(AppState::Connecting)),
        );
}

fn format_target_summary(config: &ActiveSessionConfig) -> String {
    match &config.mode {
        SessionMode::Join {
            server_addr, name, ..
        } => format!("Target: {server_addr}  |  Callsign: {name}"),
        _ => "Target: Remote Co-op Host".to_owned(),
    }
}

fn format_handshake_status(
    has_connecting: bool,
    has_connected: bool,
    session: &NetSessionState,
    watchdog: &ConnectingWatchdog,
) -> String {
    let remaining = (watchdog.duration_secs() - watchdog.elapsed_secs()).max(0.0);
    let stage = if session.has_snapshot {
        "WorldSnapshot verified — entering colony..."
    } else if has_connected && session.hello_sent_flag() {
        "Verifying mod_set_hash & awaiting WorldSnapshot..."
    } else if has_connected {
        "Link established — sending ClientHello..."
    } else if has_connecting {
        "Opening UDP Netcode link..."
    } else {
        "Initializing UDP transport..."
    };
    format!("{stage}\nTimeout in {remaining:.1}s (max {CONNECTING_TIMEOUT_SECS:.0}.0s)")
}

fn spawn_connecting_screen(
    mut commands: Commands,
    theme: Res<UiTheme>,
    config: Res<ActiveSessionConfig>,
    session: Res<NetSessionState>,
    watchdog: Res<ConnectingWatchdog>,
) {
    let target_line = format_target_summary(&config);
    let initial_status = format_handshake_status(true, false, &session, &watchdog);

    commands
        .spawn((
            screen_backdrop_bundle("ConnectingScreenRoot", &theme, false, None),
            ConnectingScreenRoot,
            DespawnOnExit(AppState::Connecting),
        ))
        .with_children(|root| {
            root.spawn(panel_frame_bundle(
                "ConnectingPanel",
                &theme,
                560.0,
                theme.row_gap_px,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Name::new("ConnectingHeading"),
                    Text::new("CONNECTING TO CO-OP HOST"),
                    theme.text_font(theme.font_size_heading_px),
                    TextColor(theme.text_title.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("ConnectingTargetText"),
                    Text::new(target_line),
                    theme.text_font(theme.font_size_body_px),
                    TextColor(theme.text_secondary.to_color()),
                    Pickable::IGNORE,
                ));
                panel.spawn((
                    Name::new("ConnectingStatusCard"),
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
                    Pickable::IGNORE,
                    children![(
                        Name::new("ConnectingStatusText"),
                        ConnectingStatusText,
                        Text::new(initial_status),
                        theme.text_font(theme.font_size_small_px),
                        TextColor(theme.accent_amber.to_color()),
                        Pickable::IGNORE,
                    )],
                ));
                panel.spawn(menu_button_bundle(
                    "ConnectingCancelBtn".to_owned(),
                    "Cancel",
                    Some("ESC"),
                    MenuAction::Lobby(LobbyMenuAction::CancelConnecting),
                    false,
                    false,
                    px(180.0),
                    &theme,
                ));
            });
        });
}

fn sync_connecting_status(
    connecting_q: Query<(), (With<Client>, With<Connecting>)>,
    connected_q: Query<(), (With<Client>, With<Connected>)>,
    session: Res<NetSessionState>,
    watchdog: Res<ConnectingWatchdog>,
    mut status_q: Query<&mut Text, With<ConnectingStatusText>>,
) {
    let next = format_handshake_status(
        !connecting_q.is_empty(),
        !connected_q.is_empty(),
        &session,
        &watchdog,
    );
    for mut text in &mut status_q {
        if text.0 != next {
            **text = next.clone();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_connecting_escape(
    keys: Res<ButtonInput<KeyCode>>,
    esc_intercepted: Res<UiEscIntercepted>,
    config: Res<ActiveSessionConfig>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut toast: ResMut<HudToast>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
) {
    if !keys.just_pressed(KeyCode::Escape) || esc_intercepted.0 {
        return;
    }
    let reason = cancel_reason(&config);
    abort_connecting_to_multiplayer(
        reason,
        &mut notice,
        &mut toast,
        &mut next_app_state,
        next_menu_screen.as_deref_mut(),
    );
}

pub(crate) fn cancel_reason(config: &ActiveSessionConfig) -> String {
    match &config.mode {
        SessionMode::Join { server_addr, .. } => {
            format!("Connection to {server_addr} canceled")
        }
        _ => "Connection canceled".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use bevy::state::app::StatesPlugin;
    use bevy::time::TimeUpdateStrategy;
    use lightyear::prelude::client::ClientPlugins;
    use lightyear::prelude::server::ServerPlugins;
    use net_protocol::{DesyncLogRole, JsonlDesyncLogger, ProtocolPlugin, lightyear_tick_duration};
    use server_headless::AuthoritativeServerPlugin;
    use sim_core::PlanetProfile;

    use crate::net::ClientNetPlugin;
    use crate::sim::{LocalSimWorld, SimPlugin};
    use crate::state::StatePlugin;
    use crate::ui::main_menu::{LobbyDraft, LobbyErrorBannerText, MultiplayerMenuRoot};
    use crate::ui::{LobbyTab, MenuToastBannerText, MenuUiPlugin};

    fn test_profile() -> PlanetProfile {
        PlanetProfile {
            id: "mars_test".to_owned(),
            name: "Mars Test".to_owned(),
            seed: 42,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        }
    }

    fn build_connecting_test_app() -> App {
        let profile = test_profile();
        let tick_duration = lightyear_tick_duration();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Client, "test"))
            .insert_resource(LocalSimWorld::new(sim_core::SimWorld::new(profile.clone())))
            .insert_resource(ActiveSessionConfig::solo_profile(profile))
            .add_plugins((
                ServerPlugins { tick_duration },
                ClientPlugins { tick_duration },
                ProtocolPlugin,
                AuthoritativeServerPlugin,
                StatePlugin {
                    initial_state: AppState::MainMenu,
                },
                SimPlugin,
                ClientNetPlugin,
                MenuUiPlugin,
            ));
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    #[test]
    fn connecting_screen_renders_status_and_cancel_returns_to_multiplayer_with_banner() {
        let mut app = build_connecting_test_app();
        let profile = test_profile();
        let unreachable_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 59991));

        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile, unreachable_addr, "JoinPeer", 901);
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::Connecting
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<ConnectingScreenRoot>>()
                .iter(app.world())
                .count(),
            1
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<Client>>()
                .iter(app.world())
                .count(),
            1
        );

        app.world_mut()
            .write_message(MenuAction::Lobby(LobbyMenuAction::CancelConnecting));
        app.update();
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Multiplayer
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<MultiplayerMenuRoot>>()
                .iter(app.world())
                .count(),
            1
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<ConnectingScreenRoot>>()
                .iter(app.world())
                .count(),
            0
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<Client>>()
                .iter(app.world())
                .count(),
            0
        );
        let draft = app.world().resource::<LobbyDraft>();
        assert_eq!(draft.active_tab, LobbyTab::Join);
        assert!(
            draft
                .status_error
                .as_deref()
                .is_some_and(|s| s.contains("canceled") && s.contains("59991"))
        );
        let banner_text = app
            .world_mut()
            .query_filtered::<&Text, With<LobbyErrorBannerText>>()
            .single(app.world())
            .expect("lobby error banner text")
            .0
            .clone();
        assert!(banner_text.contains("canceled"));
    }

    #[test]
    fn connecting_watchdog_times_out_after_5s_tears_down_client_and_shows_reason() {
        let mut app = build_connecting_test_app();
        let profile = test_profile();
        let unreachable_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 59992));

        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile, unreachable_addr, "TimeoutPeer", 902);
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        app.update();
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::Connecting
        );

        // 55 * 100ms = 5.5s exceeds CONNECTING_TIMEOUT_SECS (5.0s).
        for _ in 0..55 {
            app.update();
            if *app.world().resource::<State<AppState>>().get() == AppState::MainMenu {
                break;
            }
        }
        // Let any queued teardown settle.
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Multiplayer
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<(), With<Client>>()
                .iter(app.world())
                .count(),
            0
        );
        let draft = app.world().resource::<LobbyDraft>();
        assert_eq!(draft.active_tab, LobbyTab::Join);
        assert!(
            draft
                .status_error
                .as_deref()
                .is_some_and(|s| s.contains("timed out") && s.contains("59992"))
        );
        let toast_text = app
            .world_mut()
            .query_filtered::<&Text, With<MenuToastBannerText>>()
            .single(app.world())
            .expect("menu toast banner text")
            .0
            .clone();
        assert!(toast_text.contains("timed out"));
    }

    #[test]
    fn connecting_join_rejected_routes_to_multiplayer_with_exact_banner() {
        let profile = test_profile();
        let tick_duration = lightyear_tick_duration();

        // Start a real host with a different required mod_set_hash.
        let mut host_app = App::new();
        host_app
            .add_plugins((MinimalPlugins, StatesPlugin, bevy::input::InputPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )))
            .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "host"))
            .insert_resource(LocalSimWorld::new(sim_core::SimWorld::new(profile.clone())))
            .insert_resource(ActiveSessionConfig::host_world(
                profile.clone(),
                sim_core::SimWorld::new(profile.clone()),
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                "ModdedHost",
                [0xCD; 32],
            ))
            .add_plugins((
                ServerPlugins { tick_duration },
                ClientPlugins { tick_duration },
                ProtocolPlugin,
                AuthoritativeServerPlugin,
                StatePlugin {
                    initial_state: AppState::InGame,
                },
                SimPlugin,
                ClientNetPlugin,
                MenuUiPlugin,
            ));
        host_app.finish();
        host_app.cleanup();
        for _ in 0..10 {
            host_app.update();
            if host_app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        let host_addr = host_app
            .world_mut()
            .query_filtered::<&lightyear::prelude::LocalAddr, With<lightyear::prelude::server::Server>>()
            .single(host_app.world())
            .expect("host bound addr")
            .0;

        let mut join_app = build_connecting_test_app();
        *join_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile, host_addr, "VanillaPeer", 903);
        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        join_app.update();

        for _ in 0..30 {
            host_app.update();
            join_app.update();
            if *join_app.world().resource::<State<AppState>>().get() == AppState::MainMenu {
                break;
            }
        }
        join_app.update();

        assert_eq!(
            join_app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert_eq!(
            join_app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Multiplayer
        );
        assert_eq!(
            join_app
                .world_mut()
                .query_filtered::<(), With<Client>>()
                .iter(join_app.world())
                .count(),
            0
        );
        let draft = join_app.world().resource::<LobbyDraft>();
        assert_eq!(draft.active_tab, LobbyTab::Join);
        assert!(
            draft
                .status_error
                .as_deref()
                .is_some_and(|s| s.contains("Join rejected") && s.contains("Mod set mismatch"))
        );
    }
}
