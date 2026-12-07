//! MOD-048 Toasts (UI-04): a short message at the bottom of the window after an edit,
//! with Undo when the edit can be taken back. A newer toast replaces the one shown,
//! and each hides by itself after a few seconds.
use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor};
use bevy::feathers::tokens;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;

use crate::app::EditorSet;
use crate::project::{EditorCommand, UndoToken};
use crate::theme::{OVERLAY_Z, Tooltip, UiItem, button, readout};

// ==== Config =================================================================

/// How long a toast shows, in real seconds (API-APP-006).
const SHOW_S: f32 = 4.0;
/// How far above the bottom of the window a toast sits, clear of the status bar and
/// of the day row of the World.
const BOTTOM_PX: f32 = 80.0;
/// The space inside the card and between its words and its button, and its line.
const PAD_PX: f32 = 8.0;
const LINE_PX: f32 = 1.0;

// ==== Plugin =================================================================

/// Shows the toasts asked for, with the other overlays.
pub(super) fn plugin(app: &mut App) {
    app.add_message::<ToastRequest>()
        .add_systems(
            Update,
            (show_toast, hide_toast).chain().in_set(EditorSet::Overlay),
        )
        .add_observer(undo_on_click);
}

// ==== Events =================================================================

/// EVT-05 Asks for a toast: its words, already looked up in the table (MSG-xxx) and
/// filled in, and the edit its Undo takes back, if it has one.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToastRequest {
    pub words: String,
    pub undo: Option<UndoToken>,
}

// ==== Components =============================================================

/// CMP-15 The toast shown: how long it has left, and the edit its Undo takes back.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
struct ToastRoot {
    left_s: f32,
    undo: Option<UndoToken>,
}

/// MSG-022 The Undo button of a toast.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ToastUndo;

// ==== Systems ================================================================

/// API-APP-006 Shows the newest toast asked for, in place of the one shown.
fn show_toast(
    mut commands: Commands,
    mut requests: MessageReader<ToastRequest>,
    shown: Query<Entity, With<ToastRoot>>,
) {
    let Some(request) = requests.read().last() else {
        return;
    };
    for toast in &shown {
        commands.entity(toast).despawn();
    }
    commands
        .spawn_scene(toast(request.words.clone(), request.undo.is_some()))
        .insert(ToastRoot {
            left_s: SHOW_S,
            undo: request.undo,
        });
}

/// Hides the toast once its time is up. It counts `Time<Real>`, so a toast hides
/// while the simulation is paused too.
fn hide_toast(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut shown: Query<(Entity, &mut ToastRoot)>,
) {
    for (entity, mut toast) in &mut shown {
        toast.left_s -= time.delta_secs();
        if toast.left_s <= 0.0 {
            commands.entity(entity).despawn();
        }
    }
}

/// API-PRJ-006 The Undo of the toast was clicked: the edit it announced is taken back
/// and the toast goes.
fn undo_on_click(
    activate: On<Activate>,
    buttons: Query<(), With<ToastUndo>>,
    shown: Query<(Entity, &ToastRoot)>,
    mut commands: Commands,
    mut history: MessageWriter<EditorCommand>,
) {
    if !buttons.contains(activate.entity) {
        return;
    }
    for (entity, toast) in &shown {
        if let Some(token) = toast.undo {
            history.write(EditorCommand::Undo(Some(token)));
        }
        commands.entity(entity).despawn();
    }
}

// ==== Helpers ================================================================

/// A toast saying `words`, centred at the bottom of the window, with its Undo button
/// shown only when `undo`.
fn toast(words: String, undo: bool) -> impl Scene {
    let undo_display = if undo { Display::Flex } else { Display::None };
    bsn! {
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            bottom: px(BOTTOM_PX),
            justify_content: JustifyContent::Center,
        }
        // the full-width strip that centres the card lets the pointer through
        Pickable { should_block_lower: false, is_hoverable: false }
        GlobalZIndex(OVERLAY_Z)
        Children [
            Node {
                align_items: AlignItems::Center,
                column_gap: px(PAD_PX),
                padding: UiRect::all(px(PAD_PX)),
                border: UiRect::all(px(LINE_PX)),
            }
            ThemeBackgroundColor(tokens::MENU_BG)
            ThemeBorderColor(tokens::MENU_BORDER)
            Children [
                @readout()
                Text(words)
                --
                @button("MSG-022.label", false)
                #btnToastUndo
                UiItem("MSG-022")
                Tooltip
                ToastUndo
                Node { display: {undo_display} }
            ]
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- toast --------------------------------------------------------------

    /// UT-034 The Undo of a toast carries its External Design item and a tooltip,
    /// with its words in the table.
    #[test]
    fn the_undo_of_a_toast_is_explained() {
        assert_controls_explained(toast(String::new(), true));
    }
}
