//! Fights between animals, the damage they take and how they heal (MOD-004): two of
//! one species fight round by round, the challenged one fighting back or fleeing
//! (ALG-11); pain frightens an animal, a hurt one limps, one with no health left dies,
//! and health comes back with the game hours, faster at rest (ALG-11b).
use glam::Vec2;

use crate::agent::needs::{NEED_MAX, NEED_MIN};
use crate::agent::{Agent, AgentState};
use crate::model::{Activity, GoToTarget, Need, Reaction, Species, StepKind, Trait};
use crate::relations::note_strike;
use crate::sim::{EffectKind, Outbox};
use crate::steps::{current_step, enter_step, is_resting};
use crate::world::{Neighbour, WorldView};

// ==== Config =================================================================

/// How much fear one point of damage gives an animal that feels all its pain.
const FEAR_PER_DAMAGE: f32 = 2.0;
/// How much faster an animal heals while it rests.
const REST_HEAL_FACTOR: f32 = 2.0;

// ---- fights (ALG-11) --------------------------------------------------------

/// How far an animal looks for a rival of its species to go for, in metres.
pub(crate) const RIVAL_SEARCH_M: f32 = 12.0;
/// How close the rival must stand for a round of the fight to land, in metres.
const FIGHT_REACH_M: f32 = 4.0;
/// How long an animal waits to go for a rival again after one got away, in seconds.
pub(crate) const FIGHT_COOLDOWN_S: f32 = 60.0;
/// The damage of one round: a base, one point more per `AGGRO_PER_DAMAGE` of
/// aggression, times a draw within `ROUND_DAMAGE_DRAW`.
const ROUND_DAMAGE_BASE: f32 = 2.0;
const AGGRO_PER_DAMAGE: f32 = 20.0;
const ROUND_DAMAGE_DRAW: (f32, f32) = (0.7, 1.3);
/// A challenged animal fights back when its stubbornness and aggression pass this,
/// plus a draw below `FIGHT_BACK_DRAW`.
const FIGHT_BACK_BASE: u32 = 90;
const FIGHT_BACK_DRAW: u32 = 40;
/// The fear a challenged animal that does not fight back takes (from the prototype).
const CHALLENGE_FEAR: f32 = 45.0;

// ==== Systems ================================================================

/// API-COR-013 One round of a fight, at the end of a `Fight` step (ALG-11): the
/// animal's rival, or with none the nearest of its species, takes the round's damage
/// and is challenged once within `FIGHT_REACH_M`, and the animal's urge to fight is
/// spent. False, with nothing changed, when the rival does not stand in reach, so a
/// fight never spreads to a third animal close by.
pub fn fight(agent: &mut Agent, species: &Species, view: &dyn WorldView, out: &mut Outbox) -> bool {
    let in_reach = view.neighbours(agent.pos, FIGHT_REACH_M);
    let target = match agent.rival {
        Some(rival) => in_reach.iter().find(|n| n.id == rival).map(|n| n.id),
        None => rival_near(agent, view, FIGHT_REACH_M).map(|n| n.id),
    };
    let Some(target) = target else {
        return false;
    };
    let aggro = f32::from(agent.traits[Trait::Aggro]);
    let draw = agent.rng.range(ROUND_DAMAGE_DRAW.0, ROUND_DAMAGE_DRAW.1);
    let dmg = (ROUND_DAMAGE_BASE + aggro / AGGRO_PER_DAMAGE) * draw;
    let faction = view.factions().and_then(|f| f.of(target)).map(|f| f.id);
    let from = agent.pos;
    out.push(
        agent.id,
        EffectKind::Damage {
            target,
            dmg,
            from,
            faction,
        },
    );
    out.push(agent.id, EffectKind::Challenge { target, from });
    if species.social.is_some() {
        note_strike(agent, species, target);
    }
    agent.needs[Need::Fight] = NEED_MIN;
    true
}

/// API-COR-013 What a challenged animal does (ALG-11): it takes the challenger, animal
/// `by` at `from`, as its threat and its rival either way; one already in a fight
/// fights on; a calm one whose stubbornness and aggression beat the draw fights back,
/// entering the `Fight` step of its species; any other takes fright and runs from it.
pub fn answer_challenge(agent: &mut Agent, species: &Species, by: u32, from: Vec2) {
    agent.threat = Some(from);
    agent.rival = Some(by);
    if in_fight(agent, species) {
        return;
    }
    let will = u32::from(agent.traits[Trait::Stubborn]) + u32::from(agent.traits[Trait::Aggro]);
    let fights_back = will > FIGHT_BACK_BASE + agent.rng.below(FIGHT_BACK_DRAW);
    if fights_back
        && !matches!(agent.state, AgentState::Reacting { .. })
        && let Some((name, activity, index)) = fight_activity(species)
    {
        enter_step(agent, name, activity, index);
        return;
    }
    agent.fear = (agent.fear + CHALLENGE_FEAR).min(NEED_MAX);
}

/// API-COR-014 Hurts the animal by `dmg` (ALG-11b): its health drops, the pain
/// frightens it by what its species does not shrug off, it limps below the species'
/// share of health, and at no health left it dies. A dead animal takes no more.
pub fn apply_damage(agent: &mut Agent, species: &Species, dmg: f32) {
    if agent.state == AgentState::Dead {
        return;
    }
    let health = &species.health;
    agent.health -= dmg;
    let pain = dmg * (1.0 - health.pain_resist) * FEAR_PER_DAMAGE;
    agent.fear = (agent.fear + pain).min(NEED_MAX);
    agent.limping = agent.health / health.max < health.limp_below;
    if agent.health <= 0.0 {
        agent.health = 0.0;
        agent.goal = None;
        agent.state = AgentState::Dead;
    }
}

/// API-COR-014 Heals the animal for `delta_hours` game hours (ALG-11b): by the
/// species' rate, twice as fast at rest, never past its full health; it stops limping
/// once healed past the limp share. A dead animal stays dead.
pub fn heal(agent: &mut Agent, species: &Species, delta_hours: f32) {
    if agent.state == AgentState::Dead {
        return;
    }
    let health = &species.health;
    let rate = if is_resting(agent, species) {
        health.heal_per_h * REST_HEAL_FACTOR
    } else {
        health.heal_per_h
    };
    agent.health = (agent.health + rate * delta_hours).min(health.max);
    agent.limping = agent.health / health.max < health.limp_below;
}

// ==== Helpers ================================================================

/// The nearest animal of `agent`'s species within `radius` metres, other than itself.
pub(crate) fn rival_near<'a>(
    agent: &Agent,
    view: &'a dyn WorldView,
    radius: f32,
) -> Option<&'a Neighbour> {
    view.neighbours(agent.pos, radius)
        .into_iter()
        .filter(|n| n.species == agent.species && n.id != agent.id)
        .min_by(|a, b| {
            let (da, db) = (a.pos.distance(agent.pos), b.pos.distance(agent.pos));
            da.total_cmp(&db)
        })
}

/// Whether the animal is at a `Fight` step now.
fn in_fight(agent: &Agent, species: &Species) -> bool {
    current_step(agent, species).is_some_and(|step| step.do_ == StepKind::Fight)
}

/// Whether the animal fights now, goes for a rival, or charges (FR-909 reads it).
pub(crate) fn is_hostile(agent: &Agent, species: &Species) -> bool {
    let stepping = current_step(agent, species).is_some_and(|step| {
        matches!(
            step.do_,
            StepKind::Fight | StepKind::GoTo(GoToTarget::Rival)
        )
    });
    let charging = matches!(&agent.state, AgentState::Reacting { node, .. }
        if species.brain.threat.reactions.get(node).is_some_and(|r| r.do_ == Reaction::Charge));
    stepping || charging
}

/// API-COR-013 Sends the animal after `target` at `pos` (FR-911): it takes it as its
/// rival and its threat and starts the species' fight activity from its first step, so
/// it goes to it and fights; false when the species has no fight activity.
pub(crate) fn go_for(agent: &mut Agent, species: &Species, target: u32, pos: Vec2) -> bool {
    let Some((name, activity, _)) = fight_activity(species) else {
        return false;
    };
    agent.rival = Some(target);
    agent.threat = Some(pos);
    enter_step(agent, name, activity, 0);
    true
}

/// The first activity of the species with a `Fight` step, and where that step is.
fn fight_activity(species: &Species) -> Option<(&str, &Activity, usize)> {
    species.activities.iter().find_map(|(name, activity)| {
        let index = activity
            .steps
            .iter()
            .position(|s| s.do_ == StepKind::Fight)?;
        Some((name.as_str(), activity, index))
    })
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Curve, GoToTarget, HealthSpec, Step};
    use crate::world::{Clock, Env};

    const TOLERANCE: f32 = 1e-4;

    /// A world at noon whose animals stand as `neighbours`.
    fn world_of(neighbours: Vec<Neighbour>) -> Env {
        Env {
            neighbours,
            ..Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            })
        }
    }

    /// Animal `id` of the `test` species at `pos`, calm and choosing.
    fn animal(id: u32, pos: Vec2) -> Agent {
        let mut agent = Agent::calm();
        agent.id = id;
        agent.pos = pos;
        agent
    }

    /// A species whose `fight` activity goes for a rival, then fights.
    fn fighters() -> Species {
        let mut species = Species::diurnal(0.0);
        let step = |do_| Step {
            do_,
            secs: (1.5, 3.0),
            anim: None,
            ability: None,
        };
        let fight = Activity {
            need: Need::Fight,
            curve: Curve::Accelerating,
            weight: 1.0,
            steps: vec![
                step(StepKind::GoTo(GoToTarget::Rival)),
                step(StepKind::Fight),
            ],
        };
        species.activities.insert("fight".to_string(), fight);
        species
    }

    /// A species with `max` health that feels half its pain, limps below 40 % and
    /// heals 4 a game hour.
    fn hardy(max: f32) -> Species {
        let mut species = Species::diurnal(0.0);
        species.health = HealthSpec {
            max,
            pain_resist: 0.5,
            heal_per_h: 4.0,
            limp_below: 0.4,
        };
        species
    }

    // ---- apply_damage -------------------------------------------------------

    /// UT-165 Damage takes health and frightens by the pain felt, an animal below its
    /// limp share limps, and one with no health left dies and takes no more.
    #[test]
    fn damage_hurts_frightens_lames_and_kills() {
        let species = hardy(30.0);
        let mut agent = Agent::calm();
        agent.health = 30.0;
        apply_damage(&mut agent, &species, 10.0);
        assert!((agent.health - 20.0).abs() <= TOLERANCE);
        assert!((agent.fear - 10.0 * 0.5 * FEAR_PER_DAMAGE).abs() <= TOLERANCE);
        assert!(!agent.limping);
        apply_damage(&mut agent, &species, 10.0);
        assert!(agent.limping);
        apply_damage(&mut agent, &species, 15.0);
        assert_eq!((agent.health, &agent.state), (0.0, &AgentState::Dead));
        let fear = agent.fear;
        apply_damage(&mut agent, &species, 10.0);
        assert_eq!((agent.health, agent.fear), (0.0, fear));
    }

    // ---- heal ---------------------------------------------------------------

    /// UT-166 Health comes back by the species' rate, never past full, and the animal
    /// stops limping once healed past its limp share; a dead one stays dead.
    #[test]
    fn health_comes_back_up_to_full() {
        let species = hardy(30.0);
        let mut agent = Agent::calm();
        agent.health = 6.0;
        agent.limping = true;
        heal(&mut agent, &species, 1.0);
        assert!((agent.health - 10.0).abs() <= TOLERANCE);
        assert!(agent.limping);
        heal(&mut agent, &species, 1.0);
        assert!(!agent.limping);
        heal(&mut agent, &species, 100.0);
        assert!((agent.health - 30.0).abs() <= TOLERANCE);
        agent.health = 0.0;
        agent.state = AgentState::Dead;
        heal(&mut agent, &species, 1.0);
        assert_eq!(agent.health, 0.0);
    }

    // ---- fight --------------------------------------------------------------

    /// UT-170 A round lands on the nearest rival of the species in reach: damage by
    /// aggression within its draw, a challenge from where the animal stands, and the
    /// urge spent; with no rival in reach nothing changes, and an animal whose rival
    /// is out of reach hits no one else.
    #[test]
    fn a_round_hurts_and_challenges_the_rival_in_reach() {
        let mut agent = animal(0, Vec2::ZERO);
        agent.traits[Trait::Aggro] = 100;
        agent.needs[Need::Fight] = NEED_MAX;
        let mut stranger = animal(1, Vec2::X);
        stranger.species = "other".to_string();
        let near = animal(2, Vec2::X * (FIGHT_REACH_M / 2.0));
        let far = animal(3, Vec2::X * (FIGHT_REACH_M * 2.0));
        let world = world_of(vec![
            Neighbour::of(&agent),
            Neighbour::of(&stranger),
            Neighbour::of(&near),
            Neighbour::of(&far),
        ]);
        let mut out = Outbox::default();
        assert!(fight(&mut agent, &Species::default(), &world, &mut out));
        let base = ROUND_DAMAGE_BASE + 100.0 / AGGRO_PER_DAMAGE;
        let [first, second] = out.effects.as_slice() else {
            panic!("a round queues two effects: {:?}", out.effects);
        };
        assert!(
            matches!(first.kind, EffectKind::Damage { target: 2, dmg, .. }
            if (base * ROUND_DAMAGE_DRAW.0..=base * ROUND_DAMAGE_DRAW.1).contains(&dmg))
        );
        let challenge = EffectKind::Challenge {
            target: 2,
            from: Vec2::ZERO,
        };
        assert_eq!(second.kind, challenge);
        assert_eq!(agent.needs[Need::Fight], NEED_MIN);
        let mut alone = animal(0, Vec2::ZERO);
        alone.needs[Need::Fight] = NEED_MAX;
        let before = alone.clone();
        let mut none = Outbox::default();
        let world = world_of(vec![Neighbour::of(&stranger), Neighbour::of(&far)]);
        assert!(!fight(&mut alone, &Species::default(), &world, &mut none));
        assert_eq!((alone, none.effects.len()), (before, 0));
        let mut loyal = animal(0, Vec2::ZERO);
        loyal.rival = Some(far.id);
        let world = world_of(vec![Neighbour::of(&near), Neighbour::of(&far)]);
        assert!(!fight(
            &mut loyal,
            &Species::default(),
            &world,
            &mut Outbox::default()
        ));
    }

    // ---- answer_challenge ---------------------------------------------------

    /// UT-171 A challenged animal stubborn and aggressive enough fights back from the
    /// `Fight` step of its species and fights on when challenged again; one that is not
    /// takes fright and runs from the challenger.
    #[test]
    fn a_challenge_is_answered_by_fighting_back_or_fleeing() {
        let species = fighters();
        let from = Vec2::Y;
        let mut bold = Agent::calm();
        bold.traits[Trait::Stubborn] = 100;
        bold.traits[Trait::Aggro] = 100;
        answer_challenge(&mut bold, &species, 9, from);
        assert_eq!(bold.rival, Some(9));
        assert!(
            matches!(&bold.state, AgentState::InActivity { act, step: 1, .. } if act == "fight")
        );
        assert_eq!(bold.threat, Some(from));
        let fighting = bold.clone();
        answer_challenge(&mut bold, &species, 9, from);
        assert_eq!(bold.state, fighting.state);
        assert_eq!(bold.fear, 0.0);
        let mut timid = Agent::calm();
        answer_challenge(&mut timid, &species, 9, from);
        assert_eq!(timid.state, AgentState::Choosing);
        assert_eq!((timid.fear, timid.threat), (CHALLENGE_FEAR, Some(from)));
    }
}
