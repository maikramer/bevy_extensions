//! The frame every area shares (SCR-01): the top bar, the area rail, the Project and
//! Details panels around the main view, and the status bar.
use bevy::prelude::*;

mod dialog;
mod input;
mod layout;
mod nav;
mod status;
mod toast;
mod tooltip;

pub(crate) use dialog::{CloseDialog, DialogRequest, DialogRoot};
pub(crate) use layout::{ConnectGame, DetailsBody, MainView, ProjectBody};
pub(crate) use nav::AreaView;
pub(crate) use toast::ToastRequest;

// ==== Plugin =================================================================

/// Builds the shell: its layout, and the parts that join it step by step.
pub(super) fn plugin(app: &mut App) {
    app.add_plugins((
        dialog::plugin,
        layout::plugin,
        nav::plugin,
        input::plugin,
        status::plugin,
        toast::plugin,
        tooltip::plugin,
    ));
}
