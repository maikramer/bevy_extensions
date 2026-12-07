//! MOD-065 What the editor knows of the game it is connected to (RES-15): remote
//! debug writes it and the Brain area reads it. Shared at the top of `src/` with only
//! these two users, because feature modules never import each other.
use bevy::prelude::*;
use noetic::debug::Doing;
use noetic::noetic_core::ext::ExtNames;

// ==== Plugin =================================================================

/// Starts with no game connected.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<ConnectedGame>();
}

// ==== Resources ==============================================================

/// RES-15 The connected game, as remote debug saw it last; empty while there is none.
#[derive(Resource, Debug, Clone, PartialEq, Default)]
pub(crate) struct ConnectedGame {
    /// The extensions the game registered, whose actions the Brain library offers.
    pub(crate) extensions: ExtNames,
    /// The species of the animal picked in the live view and what it is doing, which
    /// the Brain graph outlines.
    pub(crate) followed: Option<(String, Doing)>,
}
