//! MOD-039 Undo and redo (RES-05, FR-707): every undoable edit is a `Command` sent as
//! an `EditorCommand`, applied here in order, and kept so Ctrl+Z can take it back.
use std::collections::VecDeque;

use bevy::prelude::*;

use crate::app::EditorSet;
use crate::shell::ToastRequest;

// ==== Config =================================================================

/// How many edits the undo stack keeps; past them the oldest is forgotten (RES-05).
const MAX_UNDO: usize = 200;

// ==== Plugin =================================================================

/// Applies the edits sent each frame before the views redraw (SYS-07).
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<History>()
        .add_message::<EditorCommand>()
        .add_systems(Update, apply_editor_commands.in_set(EditorSet::Apply));
}

// ==== Events =================================================================

/// EVT-04 A change to the history: an edit to make, or the last one to take back or
/// make again. The Undo of a toast carries the token of the edit it announced.
#[derive(Message)]
pub(crate) enum EditorCommand {
    Do(Box<dyn Command>),
    Undo(Option<UndoToken>),
    Redo,
}

// ==== Types ==================================================================

/// TYP-20 An undoable edit. `apply` makes it, `undo` takes it back, and `apply` again
/// makes it once more on redo, so whatever `undo` needs is kept by `apply`.
pub(crate) trait Command: Send + Sync + 'static {
    /// Makes the edit.
    fn apply(&mut self, world: &mut World);
    /// Takes the edit back, leaving the world as `apply` found it.
    fn undo(&mut self, world: &mut World);
    /// The words of the message that tells the user of the edit, offering Undo. A
    /// quiet edit has none.
    fn toast(&self) -> Option<String> {
        None
    }
}

/// Names one edit of the history, so the Undo of an old toast never takes back a
/// newer edit than the one it announced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UndoToken(u64);

// ==== Resources ==============================================================

/// RES-05 The edits that can be taken back, oldest first, and those taken back that
/// can be made again; a new edit empties the second.
#[derive(Resource, Default)]
pub(crate) struct History {
    undo: VecDeque<(UndoToken, Box<dyn Command>)>,
    redo: Vec<(UndoToken, Box<dyn Command>)>,
    last_token: u64,
}

// ==== Systems ================================================================

/// SYS-07 Runs the history changes sent since the last frame, in the order sent. It
/// takes the whole world, since an edit may touch any part of the project.
fn apply_editor_commands(world: &mut World) {
    let sent: Vec<EditorCommand> = world
        .resource_mut::<Messages<EditorCommand>>()
        .drain()
        .collect();
    for change in sent {
        match change {
            EditorCommand::Do(command) => do_command(world, command),
            EditorCommand::Undo(token) => undo(world, token),
            EditorCommand::Redo => redo(world),
        }
    }
}

// ==== Helpers ================================================================

/// Makes `command` and records it, forgetting what was taken back; its toast, if it
/// has one, offers to undo it.
fn do_command(world: &mut World, mut command: Box<dyn Command>) {
    command.apply(world);
    let toast = command.toast();
    let mut history = world.resource_mut::<History>();
    history.last_token += 1;
    let token = UndoToken(history.last_token);
    history.redo.clear();
    history.undo.push_back((token, command));
    if history.undo.len() > MAX_UNDO {
        history.undo.pop_front();
    }
    if let Some(words) = toast {
        world.write_message(ToastRequest {
            words,
            undo: Some(token),
        });
    }
}

/// API-PRJ-006 Takes back the last edit. With a token, only when it names the last
/// edit: a toast left from an older edit undoes nothing.
fn undo(world: &mut World, token: Option<UndoToken>) {
    let mut history = world.resource_mut::<History>();
    let last = history.undo.back().map(|(last, _)| *last);
    if token.is_some_and(|token| Some(token) != last) {
        return;
    }
    let Some((token, mut command)) = history.undo.pop_back() else {
        return;
    };
    command.undo(world);
    world.resource_mut::<History>().redo.push((token, command));
}

/// API-PRJ-007 Makes the last edit taken back again.
fn redo(world: &mut World) {
    let Some((token, mut command)) = world.resource_mut::<History>().redo.pop() else {
        return;
    };
    command.apply(world);
    world
        .resource_mut::<History>()
        .undo
        .push_back((token, command));
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// What the test edits change.
    #[derive(Resource, Default)]
    struct Total(i32);

    /// Adds its amount to the total.
    struct Add(i32);

    impl Command for Add {
        fn apply(&mut self, world: &mut World) {
            world.resource_mut::<Total>().0 += self.0;
        }

        fn undo(&mut self, world: &mut World) {
            world.resource_mut::<Total>().0 -= self.0;
        }
    }

    /// A world with an empty history and a total of 0.
    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<History>();
        world.init_resource::<Total>();
        world
    }

    fn total(world: &World) -> i32 {
        world.resource::<Total>().0
    }

    /// The token of the last edit that can be taken back.
    fn last_token(world: &World) -> Option<UndoToken> {
        world
            .resource::<History>()
            .undo
            .back()
            .map(|(token, _)| *token)
    }

    // ---- undo and redo ------------------------------------------------------

    /// UT-116 Undo takes the edits back newest first, redo makes them again, and
    /// either does nothing once its stack is empty.
    #[test]
    fn undo_takes_back_and_redo_makes_again() {
        let mut world = world();
        do_command(&mut world, Box::new(Add(2)));
        do_command(&mut world, Box::new(Add(3)));
        undo(&mut world, None);
        assert_eq!(total(&world), 2);
        undo(&mut world, None);
        undo(&mut world, None);
        assert_eq!(total(&world), 0);
        redo(&mut world);
        redo(&mut world);
        redo(&mut world);
        assert_eq!(total(&world), 5);
    }

    /// UT-117 A new edit forgets what was taken back, and past `MAX_UNDO` edits the
    /// oldest can no longer be taken back.
    #[test]
    fn a_new_edit_ends_redo_and_the_oldest_edit_is_forgotten() {
        let mut world = world();
        do_command(&mut world, Box::new(Add(1)));
        undo(&mut world, None);
        do_command(&mut world, Box::new(Add(10)));
        redo(&mut world);
        assert_eq!(total(&world), 10);
        for _ in 0..MAX_UNDO {
            do_command(&mut world, Box::new(Add(1)));
        }
        for _ in 0..=MAX_UNDO {
            undo(&mut world, None);
        }
        assert_eq!(total(&world), 10);
    }

    /// UT-118 The Undo of a toast takes back the edit it announced only while that is
    /// the last edit.
    #[test]
    fn a_stale_toast_undoes_nothing() {
        let mut world = world();
        do_command(&mut world, Box::new(Add(2)));
        let first = last_token(&world);
        do_command(&mut world, Box::new(Add(3)));
        undo(&mut world, first);
        assert_eq!(total(&world), 5);
        let second = last_token(&world);
        undo(&mut world, second);
        assert_eq!(total(&world), 2);
    }
}
