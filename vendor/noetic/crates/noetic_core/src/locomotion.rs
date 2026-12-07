//! How an animal wants its body to move: the movement intent Noetic hands to whoever
//! moves the body (ALG-13), and the simple mover the editor's own world uses.
use glam::Vec2;

use crate::agent::Agent;
use crate::growth::speed_factor;
use crate::model::{LocomotionKind, Species};
use crate::reaction::is_fleeing;

// ==== Config =================================================================

/// What a limping animal keeps of its speed (ALG-13).
const LIMP_SPEED_FACTOR: f32 = 0.6;

// ==== Movement ===============================================================

/// TYP-10 How the body moves: still, at a walk, hopping, running, zigzagging away or
/// flying; the game picks the animation and the speed curve for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Gait {
    #[default]
    Still,
    Walk,
    Hop,
    Run,
    Zigzag,
    Fly,
}

/// API-COR-016 The movement intent of one animal for one step: where to go, how, how
/// fast (m/s) and where to look. Noetic never moves the body itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Movement {
    pub target: Option<Vec2>,
    pub gait: Gait,
    pub speed: f32,
    pub gaze: Option<Vec2>,
}

// ==== Systems ================================================================

/// API-COR-016 The movement the animal wants now (ALG-13): toward its goal in the
/// gait of its kind, at the flee speed when it flees (a hopper zigzags) and the normal
/// speed otherwise, slower when limping; still with no goal. It never writes the
/// position.
pub fn locomotion(agent: &Agent, species: &Species) -> Movement {
    let Some(target) = agent.goal else {
        return Movement::default();
    };
    let fleeing = is_fleeing(agent, species);
    let gait = match species.locomotion.kind {
        LocomotionKind::Bird => Gait::Fly,
        LocomotionKind::Ground if fleeing && species.locomotion.hop => Gait::Zigzag,
        LocomotionKind::Ground if fleeing => Gait::Run,
        LocomotionKind::Ground if species.locomotion.hop => Gait::Hop,
        LocomotionKind::Ground => Gait::Walk,
    };
    let speed = if fleeing {
        species.locomotion.flee_speed
    } else {
        species.locomotion.speed
    };
    Movement {
        target: Some(target),
        gait,
        speed: speed * limp_factor(agent.limping) * speed_factor(agent, species),
        gaze: Some(target),
    }
}

/// The simple mover of the editor's world (ALG-13): takes the body straight toward the
/// target at the wanted speed for `dt` seconds, never past it, and turns it to face
/// where it goes. The game moves its bodies with its own navigation instead.
pub fn move_body(agent: &mut Agent, movement: &Movement, dt: f32) {
    // ponytail: a straight line with no terrain speed or obstacles; ponds and the river
    // join with the editor's terrain (M3)
    let Some(target) = movement.target else {
        return;
    };
    let to_target = target - agent.pos;
    let distance = to_target.length();
    if distance <= f32::EPSILON {
        return;
    }
    let travel = (movement.speed * dt).clamp(0.0, distance);
    agent.heading = to_target / distance;
    agent.pos += agent.heading * travel;
}

// ==== Helpers ================================================================

/// What a limping animal keeps of its speed, and 1.0 for one that walks well.
fn limp_factor(limping: bool) -> f32 {
    if limping { LIMP_SPEED_FACTOR } else { 1.0 }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const TOLERANCE: f32 = 1e-4;
    const SPEED: f32 = 2.0;

    /// A hopping ground species at `SPEED`.
    fn hopper() -> Species {
        let mut species = Species::diurnal(0.0);
        species.locomotion.speed = SPEED;
        species.locomotion.hop = true;
        species
    }

    // ---- locomotion ---------------------------------------------------------

    /// UT-074 An animal with no goal stays still.
    #[test]
    fn no_goal_means_no_movement() {
        assert_eq!(locomotion(&Agent::calm(), &hopper()), Movement::default());
    }

    /// UT-075 An animal with a goal heads for it in the gait and speed of its species,
    /// slower when it limps.
    #[test]
    fn a_goal_gives_the_species_gait_and_speed() {
        let mut agent = Agent::calm();
        agent.goal = Some(Vec2::new(10.0, 0.0));
        let movement = locomotion(&agent, &hopper());
        assert_eq!(movement.target, agent.goal);
        assert_eq!(movement.gait, Gait::Hop);
        assert!((movement.speed - SPEED).abs() <= TOLERANCE);
        agent.limping = true;
        let limping = locomotion(&agent, &hopper());
        assert!((limping.speed - SPEED * LIMP_SPEED_FACTOR).abs() <= TOLERANCE);
    }

    /// UT-087 A fleeing hopper zigzags at the flee speed of its species.
    #[test]
    fn a_fleeing_hopper_zigzags_at_flee_speed() {
        use std::collections::BTreeMap;

        use crate::agent::AgentState;
        use crate::model::{FleeTarget, Reaction, ReactionNode};

        let mut species = hopper();
        let flee = ReactionNode {
            do_: Reaction::Flee {
                to: FleeTarget::Away,
            },
            next: Vec::new(),
        };
        species.brain.threat.reactions = BTreeMap::from([("flee".to_string(), flee)]);
        let mut agent = Agent::calm();
        agent.goal = Some(Vec2::new(10.0, 0.0));
        agent.state = AgentState::Reacting {
            node: "flee".to_string(),
            t_left: 1.0,
        };
        let movement = locomotion(&agent, &species);
        assert_eq!(movement.gait, Gait::Zigzag);
        assert!((movement.speed - species.locomotion.flee_speed).abs() <= TOLERANCE);
    }

    // ---- move_body ----------------------------------------------------------

    /// UT-076 The mover goes at the wanted speed, faces where it goes and never passes
    /// the target.
    #[test]
    fn the_mover_never_passes_the_target() {
        let mut agent = Agent::calm();
        let target = Vec2::new(0.0, 3.0);
        let movement = Movement {
            target: Some(target),
            gait: Gait::Walk,
            speed: SPEED,
            gaze: None,
        };
        move_body(&mut agent, &movement, 1.0);
        assert!((agent.pos - Vec2::new(0.0, SPEED)).length() <= TOLERANCE);
        assert!((agent.heading - Vec2::Y).length() <= TOLERANCE);
        move_body(&mut agent, &movement, 10.0);
        assert!((agent.pos - target).length() <= TOLERANCE);
    }
}
