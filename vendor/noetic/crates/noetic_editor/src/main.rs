//! The Noetic editor: Brain, World, Species and Individuals areas, built with `bevy_ui` and
//! `bevy_feathers`.
use bevy::prelude::*;

mod app;
mod brain;
#[cfg(feature = "dev")]
mod dev;
mod game;
mod i18n;
mod individuals;
mod inspector;
mod io;
mod project;
mod remote;
mod shell;
mod sim_host;
mod theme;
mod world;

/// Starts the editor.
fn main() -> AppExit {
    App::new().add_plugins(app::plugin).run()
}
