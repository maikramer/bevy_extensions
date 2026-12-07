//! The editor app: Bevy with Feathers and its default dark theme (DP-05), the area the
//! editor shows (STA-01) and the order its systems run in each frame (SYS-07…09).
use bevy::camera::ClearColorConfig;
use bevy::camera::visibility::RenderLayers;
use bevy::feathers::FeathersPlugins;
use bevy::feathers::dark_theme::create_dark_theme;
use bevy::feathers::theme::UiTheme;
use bevy::feathers::tokens;
use bevy::prelude::*;

// ==== Config =================================================================

/// The window title. The name of the product is the same in every language, so it is
/// the one text that does not go through the localization table.
const APP_NAME: &str = "Noetic";
/// The camera that clears the window draws first, before the world map at -1.
const BACKDROP_ORDER: isize = -2;

// ==== Plugin =================================================================

/// Builds the editor: the window, Feathers with the dark theme unchanged, the area
/// state and the editor system sets.
pub(super) fn plugin(app: &mut App) {
    app.add_plugins((
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: APP_NAME.to_string(),
                ..default()
            }),
            ..default()
        }),
        FeathersPlugins,
    ))
    // inserted while the app is built, so every system that spawns a widget finds it
    .insert_resource(UiTheme(create_dark_theme()))
    .init_state::<Area>()
    .configure_sets(
        Update,
        (EditorSet::Apply, EditorSet::Views, EditorSet::Overlay).chain(),
    )
    .add_plugins((
        crate::project::plugin,
        crate::game::plugin,
        crate::sim_host::plugin,
        crate::shell::plugin,
        crate::brain::plugin,
        crate::world::plugin,
        crate::inspector::plugin,
        crate::io::plugin,
        crate::individuals::plugin,
        crate::remote::plugin,
    ));
    #[cfg(feature = "dev")]
    app.add_plugins(crate::dev::plugin);
    app.add_systems(Startup, spawn_camera);
}

// ==== State ==================================================================

/// STA-01 The area the main view shows. Species joins with its screens.
#[derive(States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Area {
    #[default]
    Brain,
    World,
    Individuals,
}

// ==== Sets ===================================================================

/// SYS-07…09 The order of one editor frame: commands apply and the project
/// recompiles, the views of the area redraw, then the overlays (tooltips, toasts).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditorSet {
    Apply,
    Views,
    Overlay,
}

// ==== Systems ================================================================

/// The cameras of the window: one that only clears it to the window colour, and the
/// UI camera, which draws without clearing so that the world map, drawn between them,
/// shows through the canvas of the World view.
fn spawn_camera(mut commands: Commands, theme: Res<UiTheme>) {
    commands.spawn((
        Camera2d,
        Camera {
            order: BACKDROP_ORDER,
            clear_color: ClearColorConfig::Custom(theme.color(&tokens::WINDOW_BG)),
            ..default()
        },
        RenderLayers::none(),
    ));
    commands.spawn((
        Camera2d,
        Camera {
            clear_color: ClearColorConfig::None,
            ..default()
        },
        IsDefaultUiCamera,
    ));
}
