//! Dialogs (API-APP-003, API-APP-004): one at a time over the window, asked for with a
//! `DialogRequest` and built by the feature it belongs to; Esc or its × closes it.
use bevy::prelude::*;
use bevy::ui_widgets::Activate;

// ==== Plugin =================================================================

/// Closes the dialog shown on Esc or on its ×.
pub(super) fn plugin(app: &mut App) {
    app.add_message::<DialogRequest>()
        .add_systems(Update, close_dialog_on_esc)
        .add_observer(close_dialog_on_click);
}

// ==== Events =================================================================

/// API-APP-003 Asks for a dialog; the feature it belongs to builds it.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogRequest {
    /// DLG-02 Export the species of this name.
    Export(String),
    /// DLG-03 Import a species.
    Import,
    /// DLG-04 Connect to a running game.
    Connect,
}

// ==== Components =============================================================

/// CMP-15 The root of the dialog shown; closing it despawns it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct DialogRoot;

/// The × of a dialog.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CloseDialog;

// ==== Systems ================================================================

/// API-APP-004 Esc closes the dialog shown.
fn close_dialog_on_esc(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    dialogs: Query<Entity, With<DialogRoot>>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        for dialog in &dialogs {
            commands.entity(dialog).despawn();
        }
    }
}

/// API-APP-004 The × of the dialog was clicked: it closes.
fn close_dialog_on_click(
    activate: On<Activate>,
    buttons: Query<(), With<CloseDialog>>,
    dialogs: Query<Entity, With<DialogRoot>>,
    mut commands: Commands,
) {
    if buttons.contains(activate.entity) {
        for dialog in &dialogs {
            commands.entity(dialog).despawn();
        }
    }
}
