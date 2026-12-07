//! The crate a Bevy game adds to run Noetic animals: the plugin that runs `noetic_core`
//! agents, its components and systems, `.noetic.ron` loading with hot reload, and
//! animation events for the game. Re-exports `noetic_core`, so it is the only Noetic
//! dependency a game needs.
pub use noetic_core;

pub mod asset;
pub mod debug;
pub mod nav;
pub mod plugin;
pub mod sync;
pub mod think;

// ==== Prelude ================================================================

/// What a game needs in scope to add Noetic animals: `use noetic::prelude::*;`.
pub mod prelude {
    pub use crate::asset::NoeticSpecies;
    pub use crate::nav::{MoveFailed, MoveIntent};
    pub use crate::plugin::{
        Ground, NoeticAppExt, NoeticClock, NoeticConfig, NoeticExtensions, NoeticPlugin, NoeticSet,
    };
    pub use crate::sync::{
        Burrow, Bush, Cover, Food, Home, Mud, NoeticPlayer, Tree, WaterSource, WorldViewCache,
    };
    pub use crate::think::{
        AgentBrainState, NoeticAgent, NoeticLearning, NoeticParents, NoeticPlayerAct,
    };
    pub use noetic_core::ext::{NoeticAction, NoeticCondition, NoeticSensor, UtilityCurve};
    pub use noetic_core::factions::{Faction, Factions, Stance};
    pub use noetic_core::locomotion::{Gait, Movement};
    pub use noetic_core::relations::PlayerAct;
    pub use noetic_core::world::WorldView;
}
