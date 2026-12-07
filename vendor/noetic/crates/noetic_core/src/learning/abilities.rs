//! Unlockable abilities and training (FR-804, FR-810, Q11): a species may keep
//! reactions and activities of its brain locked until an animal meets the condition it
//! gives, and may declare the reactions that training an ability grows. Experience
//! alone unlocks only what the species holds; training an unlocked ability by using
//! it unlocks the reactions it trains into. The young inherit their parents'
//! abilities as instincts, which they still unlock by living, but sooner (FR-809).
use serde::{Deserialize, Serialize};

use crate::agent::Agent;
use crate::growth::stage_of;
use crate::model::{Species, Unlock};

// ==== Config =================================================================

/// What an instinct multiplies the hours, frights and fights an ability needs by.
const INSTINCT_EASE: f32 = 0.5;
/// The frights an animal with the instinct of an ability that needs teaching must
/// live through to unlock it alone: meeting the situation once.
const INSTINCT_TAUGHT_FRIGHTS: u32 = 1;

// ==== Abilities ==============================================================

/// TYP-27 How an animal came by an ability (FR-805 shows it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnlockedBy {
    /// It met the species' condition by living.
    Experience,
    /// Another animal taught it (FR-807).
    Taught,
    /// It trained the ability this grows from (FR-810).
    Trained,
}

// ==== Systems ================================================================

/// API-COR-026 Whether `name`, a reaction node or an activity, is still locked for
/// `agent`: the species holds it as an ability, or as a reaction an ability trains
/// into, and the animal has not unlocked it.
pub fn is_locked(species: &Species, agent: &Agent, name: &str) -> bool {
    let abilities = &species.learning.abilities;
    let held = abilities.contains_key(name)
        || abilities
            .values()
            .any(|ability| ability.trains_into.iter().any(|into| into == name));
    held && !agent.learning.unlocked.contains_key(name)
}

/// API-COR-026 Unlocks every ability whose condition the animal now meets, and the
/// reactions of every unlocked ability it used `train_reps` times; a condition met by
/// teaching only comes from another animal (FR-807).
pub(crate) fn unlock(agent: &mut Agent, species: &Species) {
    for (name, ability) in &species.learning.abilities {
        let have = agent.learning.unlocked.contains_key(name);
        if !have && met(name, &ability.unlock, agent, species) {
            agent
                .learning
                .unlocked
                .insert(name.clone(), UnlockedBy::Experience);
        }
        let used = agent.learning.practice.get(name).copied().unwrap_or(0);
        if agent.learning.unlocked.contains_key(name) && used >= ability.train_reps {
            for into in &ability.trains_into {
                agent
                    .learning
                    .unlocked
                    .entry(into.clone())
                    .or_insert(UnlockedBy::Trained);
            }
        }
    }
}

/// API-COR-027 Makes `young` the newborn of `parents` (FR-809, Q14): it starts at
/// age 0, in the species' first stage, and inherits as instincts every ability its
/// parents have, not the abilities themselves.
pub fn born_of(young: &mut Agent, parents: &[&Agent]) {
    young.age_h = 0.0;
    for parent in parents {
        let abilities = parent.learning.unlocked.keys().cloned();
        young.learning.instincts.extend(abilities);
    }
}

// ==== Helpers ================================================================

/// Whether the animal meets `unlock`: it reached the stage, lived the hours, lived
/// through the frights or won the fights, each count eased by `INSTINCT_EASE` when it
/// has the instinct of the ability; one that needs teaching unlocks alone only with
/// the instinct, after `INSTINCT_TAUGHT_FRIGHTS`.
fn met(name: &str, unlock: &Unlock, agent: &Agent, species: &Species) -> bool {
    let learning = &agent.learning;
    let instinct = learning.instincts.contains(name);
    let ease = if instinct { INSTINCT_EASE } else { 1.0 };
    // a count of a few hundred at most, so its eased value fits back in a u32
    let eased = |count: u32| (count as f32 * ease).ceil() as u32;
    match unlock {
        Unlock::Stage(name) => {
            let at = |stage: &str| species.stages.iter().position(|s| s.name == stage);
            let now = stage_of(agent, species).and_then(|stage| at(&stage.name));
            now.zip(at(name)).is_some_and(|(now, needed)| now >= needed)
        }
        Unlock::LivedH(hours) => agent.age_h >= hours * ease,
        Unlock::Frights(count) => learning.frights_survived >= eased(*count),
        Unlock::FightsWon(count) => learning.fights_won >= eased(*count),
        Unlock::Taught => instinct && learning.frights_survived >= INSTINCT_TAUGHT_FRIGHTS,
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Ability;

    /// A species whose `dodge` reaction unlocks after two frights and grows `feint`
    /// after three uses.
    fn dodger() -> Species {
        let mut species = Species::default();
        species.learning.abilities.insert(
            "dodge".into(),
            Ability {
                unlock: Unlock::Frights(2),
                trains_into: vec!["feint".into()],
                train_reps: 3,
            },
        );
        species
    }

    // ---- unlock -------------------------------------------------------------

    /// UT-216 An ability stays locked until its condition is met, and what it trains
    /// into stays locked until it was used enough.
    #[test]
    fn an_ability_unlocks_by_living_and_grows_by_training() {
        let species = dodger();
        let mut agent = Agent::calm();
        assert!(is_locked(&species, &agent, "dodge"));
        assert!(is_locked(&species, &agent, "feint"));
        assert!(!is_locked(&species, &agent, "flee"));
        agent.learning.frights_survived = 2;
        unlock(&mut agent, &species);
        assert!(!is_locked(&species, &agent, "dodge"));
        assert!(is_locked(&species, &agent, "feint"));
        agent.learning.practice.insert("dodge".into(), 3);
        unlock(&mut agent, &species);
        assert_eq!(
            agent.learning.unlocked.get("feint"),
            Some(&UnlockedBy::Trained)
        );
    }

    /// UT-219 The young of a parent with an ability start at age 0 with its instinct,
    /// and unlock it after half the frights; one without the instinct needs them all.
    #[test]
    fn an_instinct_makes_an_ability_come_sooner() {
        let species = dodger();
        let mut parent = Agent::calm();
        parent
            .learning
            .unlocked
            .insert("dodge".into(), UnlockedBy::Experience);
        let mut young = Agent::calm();
        young.age_h = 50.0;
        born_of(&mut young, &[&parent]);
        assert_eq!(young.age_h, 0.0);
        assert!(young.learning.instincts.contains("dodge"));
        assert!(is_locked(&species, &young, "dodge"));
        let mut stranger = Agent::calm();
        young.learning.frights_survived = 1;
        stranger.learning.frights_survived = 1;
        unlock(&mut young, &species);
        unlock(&mut stranger, &species);
        assert!(!is_locked(&species, &young, "dodge"));
        assert!(is_locked(&species, &stranger, "dodge"));
    }

    /// UT-217 An ability that needs teaching never unlocks by living.
    #[test]
    fn a_taught_ability_never_unlocks_by_living() {
        let mut species = dodger();
        if let Some(dodge) = species.learning.abilities.get_mut("dodge") {
            dodge.unlock = Unlock::Taught;
        }
        let mut agent = Agent::calm();
        agent.learning.frights_survived = 100;
        agent.age_h = 1e6;
        unlock(&mut agent, &species);
        assert!(is_locked(&species, &agent, "dodge"));
    }
}
