//! What an animal remembers (ALG-04, API-COR-004): how used it has grown to the
//! player, and the spots where it took fright, which fade with the game hours. The
//! places it looks for are in the world itself (`WorldView::nearest`), and an alarm is
//! not remembered: it reaches the animal as fear (API-COR-008).
use glam::Vec2;

use super::{Agent, AgentState};
use crate::model::Species;
use crate::perception::{Percepts, Sense};
use crate::world::{Motion, StimulusKind};

// ==== Config =================================================================

/// How fast an animal grows used to a player it sees keeping still while it is calm,
/// per second, and how far, so a player never goes unnoticed altogether.
const HABITUATION_PER_S: f32 = 0.02;
const HABITUATION_MAX: f32 = 0.8;
/// How much a running player takes off at once of what the animal had grown used to.
const RUNNING_SHOCK: f32 = 0.3;
/// How many game hours a scare spot takes to fade away.
const SCARE_FADE_H: f32 = 24.0;
/// How close a new fright must be to an old spot to take its place instead of adding
/// another, in metres, so an animal scared over and over keeps a few spots, not
/// hundreds.
const SCARE_SAME_SPOT_M: f32 = 5.0;

// ==== Memory =================================================================

/// What an animal remembers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Memory {
    /// How much it has stopped minding the player, 0 up to `HABITUATION_MAX`.
    pub habituation: f32,
    /// Where it took fright, the freshest last.
    pub scare_spots: Vec<ScareSpot>,
    /// Whether it saw or heard the player running last time it looked, so the shock of
    /// a run comes once, when the run starts.
    pub player_running: bool,
}

/// A spot where the animal took fright, and how fresh it is, from 1 down to 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScareSpot {
    pub pos: Vec2,
    pub strength: f32,
}

impl Memory {
    /// How much of a stimulus of `kind` the animal has stopped minding: the player
    /// only; a noise always counts whole.
    pub fn habituation(&self, kind: StimulusKind) -> f32 {
        match kind {
            StimulusKind::Player => self.habituation,
            StimulusKind::Noise => 0.0,
        }
    }

    /// Remembers that the animal took fright at `pos`, in place of any spot within
    /// `SCARE_SAME_SPOT_M` of it.
    pub fn scare(&mut self, pos: Vec2) {
        self.scare_spots
            .retain(|spot| spot.pos.distance(pos) > SCARE_SAME_SPOT_M);
        self.scare_spots.push(ScareSpot { pos, strength: 1.0 });
    }

    /// Whether a spot where the animal took fright is within `radius` of `pos`.
    pub fn scare_spot_near(&self, pos: Vec2, radius: f32) -> bool {
        self.scare_spots
            .iter()
            .any(|spot| spot.pos.distance(pos) <= radius)
    }
}

// ==== Systems ================================================================

/// API-COR-004 Updates what the animal remembers after it perceived `percepts` for
/// `dt` seconds, `delta_hours` of game time: it grows used to a player it sees
/// keeping still while it is calm, a player that starts to run undoes some of that at
/// once, however often the animal thinks while the run lasts, and its scare spots
/// fade.
pub fn update_memory(
    agent: &mut Agent,
    species: &Species,
    percepts: &Percepts,
    dt: f32,
    delta_hours: f32,
) {
    let calm = !matches!(agent.state, AgentState::Reacting { .. })
        && agent.fear < species.needs.fear_threshold;
    let players = percepts
        .items
        .iter()
        .filter(|p| p.stimulus.kind == StimulusKind::Player);
    let mut still_in_sight = false;
    let mut running = false;
    for percept in players {
        still_in_sight |= percept.sense == Sense::Sight && percept.stimulus.motion == Motion::Still;
        running |= percept.stimulus.motion == Motion::Run;
    }
    let memory = &mut agent.memory;
    let run_starts = running && !memory.player_running;
    memory.player_running = running;
    if run_starts {
        memory.habituation = (memory.habituation - RUNNING_SHOCK).max(0.0);
    } else if !running && still_in_sight && calm {
        memory.habituation = (memory.habituation + HABITUATION_PER_S * dt).min(HABITUATION_MAX);
    }
    for spot in &mut memory.scare_spots {
        spot.strength -= delta_hours / SCARE_FADE_H;
    }
    memory.scare_spots.retain(|spot| spot.strength > 0.0);
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perception::Percept;
    use crate::world::Stimulus;

    const TOLERANCE: f32 = 1e-4;

    /// What an animal notices of a player moving as `motion`, by `sense`.
    fn seen(motion: Motion, sense: Sense) -> Percepts {
        Percepts {
            best: 0.5,
            items: vec![Percept {
                stimulus: Stimulus {
                    kind: StimulusKind::Player,
                    pos: Vec2::X * 10.0,
                    motion,
                    in_cover: false,
                },
                strength: 0.5,
                sense,
            }],
        }
    }

    // ---- update_memory ------------------------------------------------------

    /// UT-150 A calm animal grows used to a player it sees keeping still, up to
    /// `HABITUATION_MAX`, not while it is afraid and not to one it only hears, and a
    /// player that starts to run takes `RUNNING_SHOCK` off once, not again while it
    /// keeps running.
    #[test]
    fn a_calm_animal_grows_used_to_a_still_player() {
        let species = Species::diurnal(0.0);
        let mut agent = Agent::calm();
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Still, Sense::Sight),
            10.0,
            0.0,
        );
        assert!((agent.memory.habituation - HABITUATION_PER_S * 10.0).abs() <= TOLERANCE);
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Still, Sense::Sight),
            1000.0,
            0.0,
        );
        assert!((agent.memory.habituation - HABITUATION_MAX).abs() <= TOLERANCE);
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Run, Sense::Sight),
            0.1,
            0.0,
        );
        let after_run = HABITUATION_MAX - RUNNING_SHOCK;
        assert!((agent.memory.habituation - after_run).abs() <= TOLERANCE);
        // the run goes on: no second shock
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Run, Sense::Sight),
            0.1,
            0.0,
        );
        assert!((agent.memory.habituation - after_run).abs() <= TOLERANCE);
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Still, Sense::Hearing),
            10.0,
            0.0,
        );
        agent.fear = species.needs.fear_threshold + 1.0;
        update_memory(
            &mut agent,
            &species,
            &seen(Motion::Still, Sense::Sight),
            10.0,
            0.0,
        );
        assert!((agent.memory.habituation - after_run).abs() <= TOLERANCE);
    }

    /// UT-151 A fright near an old spot takes its place, a scare spot is near within
    /// its radius, and it fades away over `SCARE_FADE_H` game hours.
    #[test]
    fn a_scare_spot_fades_over_a_day() {
        let species = Species::diurnal(0.0);
        let mut agent = Agent::calm();
        agent.memory.scare(Vec2::X * (SCARE_SAME_SPOT_M / 2.0));
        agent.memory.scare(Vec2::ZERO);
        assert_eq!(agent.memory.scare_spots.len(), 1);
        assert!(agent.memory.scare_spot_near(Vec2::X * 5.0, 10.0));
        assert!(!agent.memory.scare_spot_near(Vec2::X * 15.0, 10.0));
        let none = Percepts::default();
        update_memory(&mut agent, &species, &none, 1.0, SCARE_FADE_H / 2.0);
        assert_eq!(agent.memory.scare_spots.len(), 1);
        update_memory(&mut agent, &species, &none, 1.0, SCARE_FADE_H);
        assert!(agent.memory.scare_spots.is_empty());
    }
}
