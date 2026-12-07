//! Teaching (FR-807): an animal learns from the animals of its species it watches
//! nearby: the abilities they have, which it unlocks once watched long enough, and a
//! part of what they learned to prefer. The young, the curious and the sociable learn
//! more, and what is taught stays weaker than what is lived.
use crate::agent::Agent;
use crate::growth::stage_of;
use crate::learning::abilities::UnlockedBy;
use crate::model::{Species, Trait};
use crate::relations::{SocialAct, note_act};
use crate::world::WorldView;

// ==== Config =================================================================

/// How near another animal must be for this one to watch it, in metres.
const WATCH_M: f32 = 8.0;
/// How much of an ability one game hour of watching teaches, for an animal of
/// middling curiosity and sociability: a whole ability in two hours.
const ABILITY_PER_H: f32 = 0.5;
/// How fast a learned preference moves toward what it watches, per game hour.
const PREFERENCE_PER_H: f32 = 0.2;
/// The share of the teacher's preference a taught one reaches at most: taught stays
/// weaker than lived.
const TAUGHT_SHARE: f32 = 0.5;
/// How much faster an animal learns from one at a `Teach` step than from one it only
/// watches (FR-807).
const TEACH_STEP_FACTOR: f32 = 3.0;
/// How much a human learns from one outside its faction, against one within.
const OUTSIDER_SHARE: f32 = 0.3;
/// How much more the young learn, in their species' first stage.
const YOUNG_FACTOR: f32 = 2.0;

// ==== Systems ================================================================

/// API-COR-028 Learns for `delta_hours` from every animal of its species within
/// `WATCH_M`: the progress toward each ability they have and it lacks, unlocked as
/// taught at 1, and its preferences moved toward `TAUGHT_SHARE` of theirs. A human
/// trusts more the one that taught it an ability (FR-902). A locked learning learns
/// nothing.
pub fn be_taught(agent: &mut Agent, species: &Species, view: &dyn WorldView, delta_hours: f32) {
    if agent.learning.locked || delta_hours <= 0.0 {
        return;
    }
    let pace = receptiveness(agent, species) * delta_hours;
    let teachers: Vec<_> = view
        .neighbours(agent.pos, WATCH_M)
        .into_iter()
        .filter(|n| n.id != agent.id && n.species == agent.species)
        .cloned()
        .collect();
    let own = agent.social.faction;
    let learning = &mut agent.learning;
    let mut teachers_of_abilities = Vec::new();
    for teacher in &teachers {
        // a human learns mostly within its faction (FR-905)
        let pace = if own.is_some() && teacher.faction != own {
            pace * OUTSIDER_SHARE
        } else {
            pace
        };
        // one that teaches on purpose teaches faster than one only watched
        let pace = if teacher.teaching {
            pace * TEACH_STEP_FACTOR
        } else {
            pace
        };
        for name in &teacher.abilities {
            let held = species.learning.abilities.contains_key(name);
            if !held || learning.unlocked.contains_key(name) {
                continue;
            }
            let progress = learning.taught.entry(name.clone()).or_insert(0.0);
            *progress += ABILITY_PER_H * pace;
            if *progress >= 1.0 {
                learning.taught.remove(name);
                learning.unlocked.insert(name.clone(), UnlockedBy::Taught);
                teachers_of_abilities.push(teacher.id);
            }
        }
        for (what, &theirs) in &teacher.shifts {
            let target = theirs * TAUGHT_SHARE;
            let own = learning.shifts.entry(what.clone()).or_insert(0.0);
            // only toward what is taught, never back from what was lived past it
            if own.abs() < target.abs() || own.signum() != target.signum() {
                *own += (target - *own) * (PREFERENCE_PER_H * pace).min(1.0);
            }
        }
    }
    if species.social.is_some() {
        for teacher in teachers_of_abilities {
            note_act(agent, teacher, SocialAct::Taught);
        }
    }
}

// ==== Helpers ================================================================

/// How readily the animal learns by watching: 0.5 to 1.5 by its curiosity and
/// sociability, twice that while young.
fn receptiveness(agent: &Agent, species: &Species) -> f32 {
    let traits = f32::from(agent.traits[Trait::Curiosity]) + f32::from(agent.traits[Trait::Social]);
    let young = species
        .stages
        .first()
        .zip(stage_of(agent, species))
        .is_some_and(|(first, now)| first.name == now.name && species.stages.len() > 1);
    let young_factor = if young { YOUNG_FACTOR } else { 1.0 };
    (0.5 + traits / 200.0) * young_factor
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::learning::Learned;
    use crate::model::{Ability, Unlock};
    use crate::world::{Clock, Env, Neighbour};

    /// A species whose `dodge` is only taught.
    fn taught_dodge() -> Species {
        let mut species = Species::default();
        let ability = Ability {
            unlock: Unlock::Taught,
            trains_into: Vec::new(),
            train_reps: 1,
        };
        species.learning.abilities.insert("dodge".into(), ability);
        species
    }

    /// A world with one teacher of the test species at `pos`, with `dodge` and a
    /// learned liking for fleeing of `flee`.
    fn with_teacher(pos: Vec2, flee: f32) -> Env {
        let mut teacher = Agent::calm();
        teacher.id = 9;
        teacher.pos = pos;
        teacher
            .learning
            .unlocked
            .insert("dodge".into(), UnlockedBy::Experience);
        teacher
            .learning
            .shifts
            .insert(Learned::Reaction("flee".into()), flee);
        Env {
            neighbours: vec![Neighbour::of(&teacher)],
            ..Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            })
        }
    }

    // ---- be_taught ----------------------------------------------------------

    /// UT-220 Watching a teacher long enough unlocks its ability as taught, and the
    /// learned preference moves toward half the teacher's, never past it.
    #[test]
    fn watching_teaches_abilities_and_part_of_a_preference() {
        let species = taught_dodge();
        let view = with_teacher(Vec2::X * 2.0, 0.4);
        let mut agent = Agent::calm();
        be_taught(&mut agent, &species, &view, 1.0);
        assert!(!agent.learning.unlocked.contains_key("dodge"));
        for _ in 0..10 {
            be_taught(&mut agent, &species, &view, 1.0);
        }
        assert_eq!(
            agent.learning.unlocked.get("dodge"),
            Some(&UnlockedBy::Taught)
        );
        let flee = agent.learning.factor(&Learned::Reaction("flee".into())) - 1.0;
        assert!(flee > 0.0 && flee <= 0.4 * TAUGHT_SHARE + 1e-6, "{flee}");
    }

    /// UT-239 A teacher at a `Teach` step teaches faster than one only watched.
    #[test]
    fn a_teach_step_teaches_faster() {
        let species = taught_dodge();
        let mut view = with_teacher(Vec2::X * 2.0, 0.0);
        let mut watched = Agent::calm();
        be_taught(&mut watched, &species, &view, 0.5);
        view.neighbours[0].teaching = true;
        let mut taught = Agent::calm();
        be_taught(&mut taught, &species, &view, 0.5);
        let progress = |a: &Agent| a.learning.taught.get("dodge").copied().unwrap_or(1.0);
        assert!(progress(&taught) > progress(&watched) * 2.0);
    }

    /// UT-221 A teacher too far away, or a locked learning, teaches nothing.
    #[test]
    fn nothing_is_taught_from_afar_or_to_a_locked_learner() {
        let species = taught_dodge();
        let mut agent = Agent::calm();
        be_taught(
            &mut agent,
            &species,
            &with_teacher(Vec2::X * 50.0, 0.4),
            100.0,
        );
        assert!(agent.learning.shifts.is_empty());
        agent.learning.locked = true;
        be_taught(&mut agent, &species, &with_teacher(Vec2::X, 0.4), 100.0);
        assert!(agent.learning.unlocked.is_empty());
    }
}
