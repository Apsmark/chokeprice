// SPDX-License-Identifier: MPL-2.0
//! Data-driven UI theme, menu layouts, action messages, and menu plugin registration.

pub mod connecting;
pub mod main_menu;
pub mod pause_menu;
pub mod save_browser;
pub mod settings_menu;
pub mod widgets;

use core::fmt;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use serde::{Deserialize, Serialize};

use crate::net::{ConnectingWatchdog, ConnectionFailureNotice};
use crate::save_io::{SaveCatalog, WorldReloaded};
use crate::settings::UserSettings;
use crate::sim::{HudToast, ToastKind};
use crate::state::MenuScreen;

/// Relative path under `assets/` for the declarative UI theme.
pub const THEME_ASSET_PATH: &str = "ui/theme.ron";
/// Relative path under `assets/` for the declarative menu item layouts.
pub const MENUS_ASSET_PATH: &str = "ui/menus.ron";

/// Resolved filesystem path to the `assets/` directory used for runtime RON scans.
#[derive(Resource, Debug, Clone)]
pub struct AssetsRootDir(pub PathBuf);

impl Default for AssetsRootDir {
    fn default() -> Self {
        Self(PathBuf::from("assets"))
    }
}

/// Directory containing `.cpsave` save slots (`./saves` by default).
#[derive(Resource, Debug, Clone)]
pub struct SavesRootDir(pub PathBuf);

impl Default for SavesRootDir {
    fn default() -> Self {
        Self(PathBuf::from("saves"))
    }
}

/// Ordered update phases for menu keyboard input, action dispatch, and reactive UI sync.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiSystemSet {
    KeyboardAndEscape,
    DispatchActions,
    SyncVisuals,
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiKeyboardSet {
    TextInput,
    EscapeHandlers,
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiSyncSet {
    DomainState,
    WidgetAppearance,
}

/// Actions targeting the Save/Load browser and Pause Save/Load panels.
#[derive(Clone, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SaveMenuAction {
    LoadSlot(String),
    ArmDelete(String),
    ConfirmDelete(String),
    PickSlotForSave(String),
    SaveFromField,
    ConfirmOverwrite,
}

/// Settings fields edited via cyclic `prev` / `next` buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SettingsCycleField {
    WindowMode,
    Resolution,
}

/// Actions targeting the shared Settings screen / Pause Settings sub-panel.
#[derive(Clone, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SettingsMenuAction {
    Cycle(SettingsCycleField, i8),
    Apply,
    ResetDefaults,
    Back,
}

/// Active tab inside [`MenuScreen::Multiplayer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LobbyTab {
    #[default]
    Host,
    Join,
}

/// World source selector inside the Multiplayer Host tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum HostWorldMode {
    #[default]
    NewPlanet,
    SavedSlot,
}

/// Actions targeting the Multiplayer Lobby (`Host` / `Join`) and `AppState::Connecting` screen.
#[derive(Clone, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LobbyMenuAction {
    SelectTab(LobbyTab),
    SelectHostWorldMode(HostWorldMode),
    SelectHostPlanet(usize),
    RandomizeHostSeed,
    SelectHostSave(usize),
    StartHost,
    StartJoin,
    CancelConnecting,
}

/// Actions targeting the Mod Manager screen ([`MenuScreen::Mods`]).
#[derive(Clone, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ModsMenuAction {
    ToggleMod(String),
    MoveUp(String),
    MoveDown(String),
    Apply,
    Refresh,
}

/// Buffered UI action message emitted by menu buttons and widget observers.
#[derive(Message, Clone, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum MenuAction {
    ContinueLatestSave,
    OpenScreen(MenuScreen),
    SelectPlanet(usize),
    RandomizeSeed,
    StartSoloGame,
    ResumeGame,
    PauseSaveGame,
    PauseLoadGame,
    PauseSettings,
    ClosePauseSubPanel,
    ReturnToMainMenu,
    ExitToDesktop,
    Saves(SaveMenuAction),
    Settings(SettingsMenuAction),
    Lobby(LobbyMenuAction),
    Mods(ModsMenuAction),
}

/// Marker for menu toast banners rendered inside Main Menu screens.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MenuToastBanner;

/// Marker for the text inside a [`MenuToastBanner`].
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct MenuToastBannerText;

pub(crate) fn menu_toast_banner_appearance(
    toast: &HudToast,
    theme: &UiTheme,
) -> (Display, Visibility, String, Color, Color, Color) {
    let (prefix, bg, border, text_color) = match toast.kind {
        ToastKind::Error => (
            "!",
            Color::srgba(0.24, 0.06, 0.06, 0.92),
            theme.accent_danger.to_color(),
            Color::srgb(1.0, 0.82, 0.78),
        ),
        ToastKind::Warning => (
            "!",
            Color::srgba(0.24, 0.16, 0.05, 0.94),
            theme.accent_amber.to_color(),
            Color::srgb(1.0, 0.92, 0.72),
        ),
        ToastKind::Info => (
            ">",
            Color::srgba(0.06, 0.16, 0.10, 0.92),
            theme.accent_ok.to_color(),
            Color::srgb(0.84, 0.98, 0.88),
        ),
    };
    match &toast.message {
        Some(msg) => (
            Display::Flex,
            Visibility::Visible,
            format!("{prefix} {msg}"),
            bg,
            border,
            text_color,
        ),
        None => (
            Display::None,
            Visibility::Hidden,
            String::new(),
            bg,
            border,
            text_color,
        ),
    }
}

/// Build a menu toast banner node as a child of a Main Menu screen root.
pub(crate) fn menu_toast_banner_bundle(theme: &UiTheme, toast: &HudToast) -> impl Bundle {
    let (display, vis, label, bg, border, text_color) = menu_toast_banner_appearance(toast, theme);
    (
        Name::new("MenuToastBanner"),
        MenuToastBanner,
        vis,
        Node {
            display,
            width: percent(100),
            padding: UiRect::axes(px(12.0), px(7.0)),
            border: UiRect::all(px(theme.border_width_px)),
            border_radius: BorderRadius::all(CornerRadius::circular(px(theme.corner_radius_px))),
            ..default()
        },
        BackgroundColor(bg),
        BorderColor::all(border),
        Pickable::IGNORE,
        children![(
            Name::new("MenuToastBannerText"),
            MenuToastBannerText,
            Text::new(label),
            theme.text_font(theme.font_size_small_px),
            TextColor(text_color),
            Pickable::IGNORE,
        )],
    )
}

fn sync_menu_toast_banners(
    toast: Res<HudToast>,
    theme: Res<UiTheme>,
    mut banner_q: Query<
        (
            &mut Node,
            &mut Visibility,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        With<MenuToastBanner>,
    >,
    mut text_q: Query<(&mut Text, &mut TextColor), With<MenuToastBannerText>>,
) {
    if !toast.is_changed() {
        return;
    }
    let (next_display, next_vis, next_label, next_bg, next_border, next_color) =
        menu_toast_banner_appearance(&toast, &theme);
    for (mut node, mut vis, mut bg, mut border) in &mut banner_q {
        node.display = next_display;
        *vis = next_vis;
        bg.0 = next_bg;
        border.set_all(next_border);
    }
    for (mut text, mut color) in &mut text_q {
        **text = next_label.clone();
        color.0 = next_color;
    }
}

/// Behavior for menu items that require save files when none exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UnavailableBehavior {
    #[default]
    Disable,
    Hide,
}

/// Serialized sRGBA color tuple `(r, g, b, a)` in `[0.0, 1.0]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RgbaColor(pub f32, pub f32, pub f32, pub f32);

impl RgbaColor {
    pub const fn to_color(self) -> Color {
        Color::srgba(self.0, self.1, self.2, self.3)
    }

    fn is_valid(self) -> bool {
        [self.0, self.1, self.2, self.3]
            .into_iter()
            .all(|c| c.is_finite() && (0.0..=1.0).contains(&c))
    }
}

/// Errors produced when parsing or validating UI `.ron` configuration files.
#[derive(Debug)]
pub enum UiConfigError {
    Parse(ron::error::SpannedError),
    InvalidField(&'static str),
}

impl fmt::Display for UiConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "failed to parse UI RON: {err}"),
            Self::InvalidField(field) => write!(f, "invalid UI RON field: {field}"),
        }
    }
}

impl std::error::Error for UiConfigError {}

/// Declarative Martian dark-slate and amber UI theme loaded from `assets/ui/theme.ron`.
#[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiTheme {
    pub backdrop_overlay: RgbaColor,
    pub panel_bg: RgbaColor,
    pub panel_border: RgbaColor,
    pub card_bg: RgbaColor,
    pub card_selected_bg: RgbaColor,
    pub card_selected_border: RgbaColor,
    pub button_bg: RgbaColor,
    pub button_hover_bg: RgbaColor,
    pub button_disabled_bg: RgbaColor,
    pub button_border: RgbaColor,
    pub button_hover_border: RgbaColor,
    pub button_disabled_border: RgbaColor,
    pub field_bg: RgbaColor,
    pub field_border: RgbaColor,
    pub field_focused_border: RgbaColor,
    pub text_title: RgbaColor,
    pub text_primary: RgbaColor,
    pub text_secondary: RgbaColor,
    pub text_muted: RgbaColor,
    pub text_disabled: RgbaColor,
    pub accent_amber: RgbaColor,
    pub accent_ok: RgbaColor,
    pub accent_danger: RgbaColor,
    pub corner_radius_px: f32,
    pub border_width_px: f32,
    pub panel_padding_px: f32,
    pub row_gap_px: f32,
    pub button_width_px: f32,
    pub button_height_px: f32,
    pub font_size_title_px: f32,
    pub font_size_subtitle_px: f32,
    pub font_size_heading_px: f32,
    pub font_size_body_px: f32,
    pub font_size_small_px: f32,
}

impl Default for UiTheme {
    fn default() -> Self {
        Self {
            backdrop_overlay: RgbaColor(0.04, 0.03, 0.04, 0.78),
            panel_bg: RgbaColor(0.06, 0.05, 0.06, 0.92),
            panel_border: RgbaColor(0.80, 0.48, 0.30, 0.88),
            card_bg: RgbaColor(0.10, 0.08, 0.09, 0.92),
            card_selected_bg: RgbaColor(0.18, 0.11, 0.08, 0.96),
            card_selected_border: RgbaColor(0.98, 0.72, 0.36, 0.98),
            button_bg: RgbaColor(0.11, 0.09, 0.10, 0.94),
            button_hover_bg: RgbaColor(0.19, 0.13, 0.11, 0.98),
            button_disabled_bg: RgbaColor(0.07, 0.06, 0.07, 0.72),
            button_border: RgbaColor(0.58, 0.36, 0.24, 0.85),
            button_hover_border: RgbaColor(0.96, 0.64, 0.36, 0.98),
            button_disabled_border: RgbaColor(0.30, 0.24, 0.22, 0.55),
            field_bg: RgbaColor(0.05, 0.04, 0.05, 0.98),
            field_border: RgbaColor(0.55, 0.36, 0.24, 0.85),
            field_focused_border: RgbaColor(0.98, 0.72, 0.36, 1.0),
            text_title: RgbaColor(0.98, 0.90, 0.72, 1.0),
            text_primary: RgbaColor(0.95, 0.90, 0.84, 1.0),
            text_secondary: RgbaColor(0.86, 0.92, 0.96, 1.0),
            text_muted: RgbaColor(0.66, 0.70, 0.76, 1.0),
            text_disabled: RgbaColor(0.48, 0.46, 0.48, 0.88),
            accent_amber: RgbaColor(0.98, 0.78, 0.38, 1.0),
            accent_ok: RgbaColor(0.45, 0.96, 0.58, 1.0),
            accent_danger: RgbaColor(0.95, 0.35, 0.28, 0.95),
            corner_radius_px: 6.0,
            border_width_px: 1.0,
            panel_padding_px: 24.0,
            row_gap_px: 10.0,
            button_width_px: 340.0,
            button_height_px: 42.0,
            font_size_title_px: 30.0,
            font_size_subtitle_px: 14.0,
            font_size_heading_px: 20.0,
            font_size_body_px: 15.0,
            font_size_small_px: 13.0,
        }
    }
}

impl UiTheme {
    /// Parse and validate a theme from RON text.
    pub fn from_ron_str(source: &str) -> Result<Self, UiConfigError> {
        let theme: Self = ron::from_str(source).map_err(UiConfigError::Parse)?;
        theme.validate()?;
        Ok(theme)
    }

    /// Validate all color ranges and sizing invariants.
    pub fn validate(&self) -> Result<(), UiConfigError> {
        let colors = [
            ("backdrop_overlay", self.backdrop_overlay),
            ("panel_bg", self.panel_bg),
            ("panel_border", self.panel_border),
            ("card_bg", self.card_bg),
            ("card_selected_bg", self.card_selected_bg),
            ("card_selected_border", self.card_selected_border),
            ("button_bg", self.button_bg),
            ("button_hover_bg", self.button_hover_bg),
            ("button_disabled_bg", self.button_disabled_bg),
            ("button_border", self.button_border),
            ("button_hover_border", self.button_hover_border),
            ("button_disabled_border", self.button_disabled_border),
            ("field_bg", self.field_bg),
            ("field_border", self.field_border),
            ("field_focused_border", self.field_focused_border),
            ("text_title", self.text_title),
            ("text_primary", self.text_primary),
            ("text_secondary", self.text_secondary),
            ("text_muted", self.text_muted),
            ("text_disabled", self.text_disabled),
            ("accent_amber", self.accent_amber),
            ("accent_ok", self.accent_ok),
            ("accent_danger", self.accent_danger),
        ];
        for (name, color) in colors {
            if !color.is_valid() {
                return Err(UiConfigError::InvalidField(name));
            }
        }

        let non_negative = [
            ("corner_radius_px", self.corner_radius_px),
            ("border_width_px", self.border_width_px),
            ("panel_padding_px", self.panel_padding_px),
            ("row_gap_px", self.row_gap_px),
        ];
        for (name, val) in non_negative {
            if !val.is_finite() || val < 0.0 {
                return Err(UiConfigError::InvalidField(name));
            }
        }

        let positive = [
            ("button_width_px", self.button_width_px),
            ("button_height_px", self.button_height_px),
            ("font_size_title_px", self.font_size_title_px),
            ("font_size_subtitle_px", self.font_size_subtitle_px),
            ("font_size_heading_px", self.font_size_heading_px),
            ("font_size_body_px", self.font_size_body_px),
            ("font_size_small_px", self.font_size_small_px),
        ];
        for (name, val) in positive {
            if !val.is_finite() || val <= 0.0 {
                return Err(UiConfigError::InvalidField(name));
            }
        }

        Ok(())
    }

    /// Load `assets/ui/theme.ron` or fall back to compiled defaults if missing/malformed.
    pub fn load_or_default(assets_dir: &Path) -> Self {
        let path = assets_dir.join(THEME_ASSET_PATH);
        let Ok(source) = fs::read_to_string(&path) else {
            warn!(
                "UI theme asset missing or unreadable at {}; using compiled defaults",
                path.display()
            );
            return Self::default();
        };

        match Self::from_ron_str(&source) {
            Ok(theme) => theme,
            Err(err) => {
                warn!(
                    "Invalid UI theme RON at {} ({err}); using compiled defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Build a Bevy `0.20` [`TextFont`] pinned to logical pixels.
    pub fn text_font(&self, size_px: f32) -> TextFont {
        TextFont {
            font: FontSource::default(),
            font_size: FontSize::Px(size_px),
            ..default()
        }
    }

    /// Atomically apply a partial [`UiThemeOverride`] onto `self`, validating before committing.
    ///
    /// # Errors
    ///
    /// Returns [`UiConfigError::InvalidField`] without mutating `self` if any color or size is invalid.
    pub fn apply_override(&mut self, patch: &UiThemeOverride) -> Result<(), UiConfigError> {
        let mut candidate = self.clone();
        macro_rules! apply_opt {
            ($($field:ident),+ $(,)?) => {
                $(
                    if let Some(val) = patch.$field {
                        candidate.$field = val;
                    }
                )+
            };
        }
        apply_opt!(
            backdrop_overlay,
            panel_bg,
            panel_border,
            card_bg,
            card_selected_bg,
            card_selected_border,
            button_bg,
            button_hover_bg,
            button_disabled_bg,
            button_border,
            button_hover_border,
            button_disabled_border,
            field_bg,
            field_border,
            field_focused_border,
            text_title,
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            accent_amber,
            accent_ok,
            accent_danger,
            corner_radius_px,
            border_width_px,
            panel_padding_px,
            row_gap_px,
            button_width_px,
            button_height_px,
            font_size_title_px,
            font_size_subtitle_px,
            font_size_heading_px,
            font_size_body_px,
            font_size_small_px,
        );
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }
}

/// Partial theme override parsed from an enabled mod's `ui/theme.ron` file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiThemeOverride {
    pub backdrop_overlay: Option<RgbaColor>,
    pub panel_bg: Option<RgbaColor>,
    pub panel_border: Option<RgbaColor>,
    pub card_bg: Option<RgbaColor>,
    pub card_selected_bg: Option<RgbaColor>,
    pub card_selected_border: Option<RgbaColor>,
    pub button_bg: Option<RgbaColor>,
    pub button_hover_bg: Option<RgbaColor>,
    pub button_disabled_bg: Option<RgbaColor>,
    pub button_border: Option<RgbaColor>,
    pub button_hover_border: Option<RgbaColor>,
    pub button_disabled_border: Option<RgbaColor>,
    pub field_bg: Option<RgbaColor>,
    pub field_border: Option<RgbaColor>,
    pub field_focused_border: Option<RgbaColor>,
    pub text_title: Option<RgbaColor>,
    pub text_primary: Option<RgbaColor>,
    pub text_secondary: Option<RgbaColor>,
    pub text_muted: Option<RgbaColor>,
    pub text_disabled: Option<RgbaColor>,
    pub accent_amber: Option<RgbaColor>,
    pub accent_ok: Option<RgbaColor>,
    pub accent_danger: Option<RgbaColor>,
    pub corner_radius_px: Option<f32>,
    pub border_width_px: Option<f32>,
    pub panel_padding_px: Option<f32>,
    pub row_gap_px: Option<f32>,
    pub button_width_px: Option<f32>,
    pub button_height_px: Option<f32>,
    pub font_size_title_px: Option<f32>,
    pub font_size_subtitle_px: Option<f32>,
    pub font_size_heading_px: Option<f32>,
    pub font_size_body_px: Option<f32>,
    pub font_size_small_px: Option<f32>,
}

impl UiThemeOverride {
    /// Parse a partial UI theme override from RON text.
    ///
    /// Supports both implicit `Some` syntax (`corner_radius_px: 8.0`) and explicit `Some(...)`.
    ///
    /// # Errors
    ///
    /// Returns [`UiConfigError::Parse`] if RON decoding fails.
    pub fn from_ron_str(source: &str) -> Result<Self, UiConfigError> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(source)
            .map_err(UiConfigError::Parse)
    }
}

const fn default_true() -> bool {
    true
}

/// Declarative entry describing a button on the Home or Pause menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItemSpec {
    pub id: String,
    pub label: String,
    pub action: MenuAction,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub requires_saves: bool,
    #[serde(default)]
    pub when_unavailable: UnavailableBehavior,
}

/// Declarative menu item lists and headings loaded from `assets/ui/menus.ron`.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuLayout {
    pub title: String,
    pub subtitle: String,
    pub pause_title: String,
    pub main_items: Vec<MenuItemSpec>,
    pub pause_items: Vec<MenuItemSpec>,
}

impl Default for MenuLayout {
    fn default() -> Self {
        Self {
            title: "CHOKEPRICE".to_owned(),
            subtitle: "Martian Industrial & Rival Economic Strategy".to_owned(),
            pause_title: "OPERATIONS PAUSED".to_owned(),
            main_items: vec![
                MenuItemSpec {
                    id: "continue".to_owned(),
                    label: "Continue".to_owned(),
                    action: MenuAction::ContinueLatestSave,
                    enabled: true,
                    badge: None,
                    requires_saves: true,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "new_game".to_owned(),
                    label: "New Game".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::NewGame),
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "load_game".to_owned(),
                    label: "Load Game".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::LoadGame),
                    enabled: true,
                    badge: None,
                    requires_saves: true,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "multiplayer".to_owned(),
                    label: "Multiplayer".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::Multiplayer),
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "mods".to_owned(),
                    label: "Mods".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::Mods),
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "settings".to_owned(),
                    label: "Settings".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::Settings),
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "about".to_owned(),
                    label: "About".to_owned(),
                    action: MenuAction::OpenScreen(MenuScreen::About),
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "exit".to_owned(),
                    label: "Exit to Desktop".to_owned(),
                    action: MenuAction::ExitToDesktop,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
            ],
            pause_items: vec![
                MenuItemSpec {
                    id: "resume".to_owned(),
                    label: "Resume".to_owned(),
                    action: MenuAction::ResumeGame,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "save_game".to_owned(),
                    label: "Save Game".to_owned(),
                    action: MenuAction::PauseSaveGame,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "load_game".to_owned(),
                    label: "Load Game".to_owned(),
                    action: MenuAction::PauseLoadGame,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "settings".to_owned(),
                    label: "Settings".to_owned(),
                    action: MenuAction::PauseSettings,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "return_menu".to_owned(),
                    label: "Return to Menu".to_owned(),
                    action: MenuAction::ReturnToMainMenu,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
                MenuItemSpec {
                    id: "exit_desktop".to_owned(),
                    label: "Exit to Desktop".to_owned(),
                    action: MenuAction::ExitToDesktop,
                    enabled: true,
                    badge: None,
                    requires_saves: false,
                    when_unavailable: UnavailableBehavior::Disable,
                },
            ],
        }
    }
}

impl MenuLayout {
    /// Parse and validate a menu layout from RON text.
    pub fn from_ron_str(source: &str) -> Result<Self, UiConfigError> {
        let layout: Self = ron::from_str(source).map_err(UiConfigError::Parse)?;
        layout.validate()?;
        Ok(layout)
    }

    /// Validate headings and item entries for both Home and Pause menus.
    pub fn validate(&self) -> Result<(), UiConfigError> {
        if self.title.trim().is_empty() {
            return Err(UiConfigError::InvalidField("title"));
        }
        if self.pause_title.trim().is_empty() {
            return Err(UiConfigError::InvalidField("pause_title"));
        }
        validate_menu_items("main_items", &self.main_items)?;
        validate_menu_items("pause_items", &self.pause_items)?;
        Ok(())
    }

    /// Load `assets/ui/menus.ron` or fall back to compiled defaults if missing/malformed.
    pub fn load_or_default(assets_dir: &Path) -> Self {
        let path = assets_dir.join(MENUS_ASSET_PATH);
        let Ok(source) = fs::read_to_string(&path) else {
            warn!(
                "Menu layout asset missing or unreadable at {}; using compiled defaults",
                path.display()
            );
            return Self::default();
        };

        match Self::from_ron_str(&source) {
            Ok(layout) => layout,
            Err(err) => {
                warn!(
                    "Invalid menu layout RON at {} ({err}); using compiled defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }
}

fn validate_menu_items(field: &'static str, items: &[MenuItemSpec]) -> Result<(), UiConfigError> {
    if items.is_empty() {
        return Err(UiConfigError::InvalidField(field));
    }
    let mut seen_ids = BTreeSet::new();
    for item in items {
        if item.id.trim().is_empty() {
            return Err(UiConfigError::InvalidField("item.id"));
        }
        if item.label.trim().is_empty() {
            return Err(UiConfigError::InvalidField("item.label"));
        }
        if !seen_ids.insert(item.id.as_str()) {
            return Err(UiConfigError::InvalidField("duplicate item.id"));
        }
    }
    Ok(())
}

/// Plugin registering RON UI configuration, reusable widget observers, and Main/Pause menus.
pub struct MenuUiPlugin;

impl Plugin for MenuUiPlugin {
    fn build(&self, app: &mut App) {
        let assets_dir = app
            .world()
            .get_resource::<AssetsRootDir>()
            .map_or_else(|| PathBuf::from("assets"), |res| res.0.clone());
        if app.world().get_resource::<AssetsRootDir>().is_none() {
            app.insert_resource(AssetsRootDir(assets_dir.clone()));
        }
        if app.world().get_resource::<SavesRootDir>().is_none() {
            app.insert_resource(SavesRootDir::default());
        }
        if app.world().get_resource::<SaveCatalog>().is_none() {
            app.init_resource::<SaveCatalog>();
        }
        if app.world().get_resource::<UserSettings>().is_none() {
            app.init_resource::<UserSettings>();
        }
        if app
            .world()
            .get_resource::<ConnectionFailureNotice>()
            .is_none()
        {
            app.init_resource::<ConnectionFailureNotice>();
        }
        if app.world().get_resource::<ConnectingWatchdog>().is_none() {
            app.init_resource::<ConnectingWatchdog>();
        }

        if !app.world().contains_resource::<Messages<WorldReloaded>>() {
            app.add_message::<WorldReloaded>();
        }

        if app
            .world()
            .get_resource::<crate::mods::ModRegistry>()
            .is_none()
        {
            crate::mods::ModPlugin.build(app);
        }

        let layout = MenuLayout::load_or_default(&assets_dir);

        if app.world().get_resource::<UiTheme>().is_none() {
            let theme = UiTheme::load_or_default(&assets_dir);
            app.insert_resource(theme);
        }
        app.insert_resource(layout)
            .register_type::<MenuToastBanner>()
            .register_type::<MenuToastBannerText>()
            .add_message::<MenuAction>()
            .register_type::<MenuAction>()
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
            )
            .add_systems(
                Update,
                sync_menu_toast_banners.in_set(UiSyncSet::WidgetAppearance),
            );

        widgets::register_widget_plugin(app);
        main_menu::register_main_menu_plugin(app);
        connecting::register_connecting_plugin(app);
        pause_menu::register_pause_menu_plugin(app);
        save_browser::register_save_browser_plugin(app);
        settings_menu::register_settings_menu_plugin(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_ron_parses_valid_palette_and_partial_overrides() {
        let partial = r#"
            (
                panel_border: (0.90, 0.50, 0.25, 1.0),
                corner_radius_px: 8.0,
            )
        "#;

        let parsed = UiTheme::from_ron_str(partial).expect("partial theme RON must parse");
        assert_eq!(parsed.panel_border, RgbaColor(0.90, 0.50, 0.25, 1.0));
        assert!((parsed.corner_radius_px - 8.0).abs() < f32::EPSILON);
        assert_eq!(parsed.panel_bg, UiTheme::default().panel_bg);
        assert_eq!(parsed.button_height_px, UiTheme::default().button_height_px);
    }

    #[test]
    fn theme_fallback_returns_compiled_defaults_on_malformed_invalid_or_missing_ron() {
        assert!(UiTheme::from_ron_str("not valid ron (((").is_err());
        assert!(matches!(
            UiTheme::from_ron_str("(button_height_px: 0.0)"),
            Err(UiConfigError::InvalidField("button_height_px"))
        ));
        assert!(matches!(
            UiTheme::from_ron_str("(panel_bg: (1.5, 0.0, 0.0, 1.0))"),
            Err(UiConfigError::InvalidField("panel_bg"))
        ));

        let missing = std::env::temp_dir().join("chokeprice_nonexistent_theme_dir_phase3");
        assert_eq!(UiTheme::load_or_default(&missing), UiTheme::default());
    }

    #[test]
    fn theme_override_layers_partial_fields_and_rejects_invalid_values() {
        let mut theme = UiTheme::default();
        let patch_a = UiThemeOverride::from_ron_str(
            r#"(panel_border: (0.20, 0.80, 0.90, 1.0), corner_radius_px: 10.0)"#,
        )
        .expect("patch A parses");
        let patch_b =
            UiThemeOverride::from_ron_str(r#"(corner_radius_px: 4.0)"#).expect("patch B parses");

        theme.apply_override(&patch_a).expect("apply patch A");
        theme.apply_override(&patch_b).expect("apply patch B");

        assert_eq!(theme.panel_border, RgbaColor(0.20, 0.80, 0.90, 1.0));
        assert!((theme.corner_radius_px - 4.0).abs() < f32::EPSILON);

        let before = theme.clone();
        let invalid =
            UiThemeOverride::from_ron_str("(font_size_body_px: 0.0)").expect("invalid parses");
        assert!(matches!(
            theme.apply_override(&invalid),
            Err(UiConfigError::InvalidField("font_size_body_px"))
        ));
        assert_eq!(theme, before);
    }

    #[test]
    fn menu_layout_ron_parses_declaratively_and_defaults_enabled_true() {
        let custom = r#"
            (
                title: "TEST OPS",
                subtitle: "Custom Sector",
                pause_title: "HOLD",
                main_items: [
                    (id: "play", label: "Deploy", action: OpenScreen(NewGame)),
                    (id: "quit", label: "Quit", action: ExitToDesktop, badge: Some("BYE")),
                ],
                pause_items: [
                    (id: "resume", label: "Resume", action: ResumeGame),
                ],
            )
        "#;

        let parsed = MenuLayout::from_ron_str(custom).expect("custom menu RON must parse");
        assert_eq!(parsed.title, "TEST OPS");
        assert_eq!(parsed.main_items.len(), 2);
        assert!(parsed.main_items[0].enabled);
        assert_eq!(parsed.main_items[1].badge.as_deref(), Some("BYE"));
        assert_eq!(parsed.pause_items[0].action, MenuAction::ResumeGame);
    }

    #[test]
    fn menu_layout_fallback_returns_compiled_defaults_on_malformed_empty_or_missing_ron() {
        assert!(MenuLayout::from_ron_str("{{bad").is_err());
        assert!(matches!(
            MenuLayout::from_ron_str("(main_items: [])"),
            Err(UiConfigError::InvalidField("main_items"))
        ));
        assert!(matches!(
            MenuLayout::from_ron_str(
                r#"(
                    main_items: [
                        (id: "dup", label: "One", action: ExitToDesktop),
                        (id: "dup", label: "Two", action: ExitToDesktop),
                    ]
                )"#
            ),
            Err(UiConfigError::InvalidField("duplicate item.id"))
        ));

        let missing = std::env::temp_dir().join("chokeprice_nonexistent_menus_dir_phase3");
        assert_eq!(MenuLayout::load_or_default(&missing), MenuLayout::default());
    }
}
