//! Needs, perception, memory, fear, the reaction graph and activity choice (Utility) and
//! execution (behavior tree), as a pure `tick` with no Bevy dependency.
// no panic in core (EP-01): an unwrap is a panic waiting for a bad file
#![deny(clippy::unwrap_used)]

pub mod agent;
pub mod conflict;
pub mod emotion;
pub mod ext;
pub mod factions;
pub mod growth;
pub mod io;
pub mod learning;
pub mod locomotion;
pub mod model;
pub mod perception;
pub mod personality;
pub mod reaction;
pub mod relations;
pub mod rng;
pub mod sandbox;
pub mod sim;
pub mod social;
pub mod steps;
pub mod territory;
pub mod utility;
pub mod world;
