//! How afraid an animal is: fear rises with what it notices, by its personality, and
//! fades on its own (ALG-05).
use crate::agent::Agent;
use crate::agent::needs::{NEED_MAX, NEED_MIN};
use crate::model::{Meaning, Trait};
use crate::perception::Percepts;
use crate::world::WorldView;

// ==== Config =================================================================

/// Fear gain of an animal born with no fear at all (ALG-05, from the prototype).
const FEAR_GAIN_BASE: f32 = 0.4;
/// Gain added by a fear trait of 100.
const FEAR_GAIN_PER_TRAIT: f32 = 1.2;
/// Fear per second a percept of strength 1 brings, before the gain.
const FEAR_PER_PERCEPT_S: f32 = 60.0;
/// Fear that fades per second in an animal of average fear, before its trait.
const FEAR_DECAY_PER_S: f32 = 8.0;
/// Decay factor of an animal born with all the fear there is; less fear fades faster.
const FEAR_DECAY_BASE: f32 = 0.5;
/// How much faster fear grows within `SCARE_NEAR_M` of a spot where the animal took
/// fright before (ALG-04).
const SCARE_SPOT_GAIN: f32 = 1.2;
const SCARE_NEAR_M: f32 = 10.0;
/// How much faster fear fades within `SAFE_MARK_NEAR_M` of a Safe mark of the
/// animal's own species (ALG-05, FR-506).
const SAFE_MARK_DECAY: f32 = 1.5;
const SAFE_MARK_NEAR_M: f32 = 6.0;

// ==== Systems ================================================================

/// API-COR-005 Moves the fear of the animal for `dt` seconds (ALG-05): it rises by the
/// strongest percept, more in a fearful animal, and fades at a rate that is slower the
/// more fearful the animal was born, and faster near a spot where it took fright
/// before; it fades faster near a Safe mark of its own species, and stays within
/// 0–100.
pub fn update_fear(agent: &mut Agent, percepts: &Percepts, view: &dyn WorldView, dt: f32) {
    let trait_fear = f32::from(agent.traits[Trait::Fear]) / 100.0;
    let gain = percepts.best
        * (FEAR_GAIN_BASE + trait_fear * FEAR_GAIN_PER_TRAIT)
        * FEAR_PER_PERCEPT_S
        * dt
        * if agent.memory.scare_spot_near(agent.pos, SCARE_NEAR_M) {
            SCARE_SPOT_GAIN
        } else {
            1.0
        };
    let safe = view
        .marks_near(agent.pos, SAFE_MARK_NEAR_M)
        .iter()
        .any(|mark| mark.species == agent.species && mark.meaning == Meaning::Safe);
    let decay = FEAR_DECAY_PER_S
        * (FEAR_DECAY_BASE + (1.0 - trait_fear))
        * if safe { SAFE_MARK_DECAY } else { 1.0 };
    agent.fear = (agent.fear + gain - decay * dt).clamp(NEED_MIN, NEED_MAX);
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::model::MarkKind;
    use crate::world::{Clock, Env, ScentMark};

    const TOLERANCE: f32 = 1e-4;
    /// A world with nothing in it, at noon.
    const NOWHERE: Clock = Clock {
        hour: 12.0,
        secs_per_game_hour: 60.0,
    };

    /// What the animal noticed, all of it at `best`.
    fn noticed(best: f32) -> Percepts {
        Percepts {
            best,
            items: Vec::new(),
        }
    }

    // ---- update_fear --------------------------------------------------------

    /// UT-022 The most fearful animal, seeing a threat at full strength for 0.1 s,
    /// gains 9.6 fear before it fades.
    #[test]
    fn a_full_percept_scares_a_fearful_animal_fast() {
        let mut agent = Agent::calm();
        agent.traits[Trait::Fear] = 100;
        let dt = 0.1;
        update_fear(&mut agent, &noticed(1.0), &NOWHERE, dt);
        let decay = FEAR_DECAY_PER_S * FEAR_DECAY_BASE * dt;
        assert!((agent.fear - (9.6 - decay)).abs() <= TOLERANCE);
    }

    /// UT-152 Near a spot where it took fright before, fear grows `SCARE_SPOT_GAIN`
    /// times as fast.
    #[test]
    fn fear_grows_faster_near_a_scare_spot() {
        let dt = 0.1;
        let mut far = Agent::calm();
        update_fear(&mut far, &noticed(1.0), &NOWHERE, dt);
        let mut near = Agent::calm();
        near.memory.scare(near.pos + Vec2::X * (SCARE_NEAR_M / 2.0));
        update_fear(&mut near, &noticed(1.0), &NOWHERE, dt);
        let gain = FEAR_GAIN_BASE * FEAR_PER_PERCEPT_S * dt;
        let faded = gain - far.fear;
        assert!((near.fear - (gain * SCARE_SPOT_GAIN - faded)).abs() <= TOLERANCE);
    }

    /// UT-082 With nothing noticed fear fades, and never below zero.
    #[test]
    fn fear_fades_down_to_zero() {
        let mut agent = Agent::calm();
        agent.fear = 1.0;
        update_fear(&mut agent, &noticed(0.0), &NOWHERE, 1.0);
        assert!((agent.fear - NEED_MIN).abs() <= TOLERANCE);
    }

    /// UT-177 Fear fades `SAFE_MARK_DECAY` times as fast within `SAFE_MARK_NEAR_M` of a
    /// Safe mark of the animal's own species, and not near another species' one or a
    /// Territory mark.
    #[test]
    fn fear_fades_faster_by_a_safe_mark_of_its_own() {
        let mark = |species: &str, meaning| ScentMark {
            faction: None,
            species: species.to_string(),
            kind: MarkKind::Urine,
            meaning,
            pos: Vec2::X * (SAFE_MARK_NEAR_M / 2.0),
            age_h: 0.0,
            lasts_h: 48.0,
        };
        let world = |marks| Env {
            marks,
            ..Env::new(NOWHERE)
        };
        let fade = |world: &Env| {
            let mut agent = Agent::calm();
            agent.fear = 50.0;
            update_fear(&mut agent, &noticed(0.0), world, 1.0);
            50.0 - agent.fear
        };
        let plain = fade(&world(Vec::new()));
        let safe = fade(&world(vec![mark("test", Meaning::Safe)]));
        assert!((safe - plain * SAFE_MARK_DECAY).abs() <= TOLERANCE);
        let others = vec![
            mark("other", Meaning::Safe),
            mark("test", Meaning::Territory),
        ];
        assert!((fade(&world(others)) - plain).abs() <= TOLERANCE);
    }
}
