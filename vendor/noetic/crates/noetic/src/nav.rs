//! The movement intent Noetic hands to the game, and the game's answer when it cannot
//! get there (API-RT-008). Noetic only thinks; the game moves the body.
use bevy::prelude::*;
use noetic_core::locomotion::Movement;

// ==== Components =============================================================

/// CMP-06 API-RT-008 Where and how the animal wants to move this fixed step: target
/// on the ground plane, gait, speed (m/s) and gaze. `act_system` writes it every fixed
/// step; the game moves the `Transform` toward the target with its own navigation.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct MoveIntent(pub Movement);

/// CMP-06 The game inserts it when the animal cannot reach its target: the step fails
/// and Noetic removes the marker. Without it a move ends at its longest time.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MoveFailed;
