//! MOD-067 Experience and learned preferences (FR-802, FR-803, FR-808): an animal
//! records how each fright and each activity turned out, and leans its own reaction
//! chances and activity weights toward what kept it alive and unhurt (Q9), within the
//! bounds its species sets; what it does not use again fades over game time. Learning
//! changes the animal, never its species.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, AgentState};
use crate::model::{LearningSpec, Species};
use crate::rng::{weighted_pick, weighted_pick_by};
use abilities::{UnlockedBy, is_locked, unlock};

pub mod abilities;
pub mod teaching;

// ==== Config =================================================================

/// The health an animal may lose in an episode and still count as unhurt.
const HURT_EPS: f32 = 0.01;
/// The share of its full health an animal may lose in a fight it still wins.
const FIGHT_WON_LOSS: f32 = 0.15;
/// How many applied outcomes an animal keeps for the editor to show (FR-805).
const EVENTS_MAX: usize = 20;
/// A learned shift closer to 0 than this is forgotten altogether.
const SHIFT_EPS: f32 = 1e-4;

// ==== Learning ===============================================================

/// TYP-27 What a learned value belongs to: a node of the reaction graph or an
/// activity, by its name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Learned {
    Reaction(String),
    Activity(String),
}

/// TYP-27 How one episode turned out, waiting for the next think to learn from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    /// A fright ended: the reactions taken, whether it got hurt and whether the
    /// danger ended no nearer than it began.
    Fright {
        reactions: Vec<String>,
        hurt: bool,
        kept_away: bool,
    },
    /// An activity ran to its end: the health it lost on the way, and whether it was
    /// a fight.
    Activity {
        name: String,
        health_lost: f32,
        fight: bool,
    },
}

/// TYP-27 One outcome learned from, as the editor lists it: what it moved, which
/// way, and at what age.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearnEvent {
    pub what: Learned,
    pub good: bool,
    pub age_h: f32,
}

/// The fright in course: the reactions taken so far, the health it began with, and
/// how far the danger was then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fright {
    pub reactions: Vec<String>,
    pub health: f32,
    pub danger_m: f32,
}

/// TYP-27 What one animal has learned (FR-802, FR-803): the shift of each reaction's
/// chance and each activity's weight from its species' (−bound to +bound), the
/// episodes in course and the outcomes not yet learned from, the last outcomes
/// learned, how many frights it lived through and fights it won or lost, and whether
/// the user locked it (FR-805). It saves and loads with serde (FR-806): the episodes
/// in course and the outcomes not yet learned from are left out, and the shifts are
/// written as pairs, so JSON takes them too.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Learning {
    #[serde(with = "as_pairs")]
    pub shifts: BTreeMap<Learned, f32>,
    #[serde(skip)]
    pub fright: Option<Fright>,
    /// The activity in course and the health it began with.
    #[serde(skip)]
    pub activity: Option<(String, f32)>,
    #[serde(skip)]
    pub outcomes: Vec<Outcome>,
    pub events: Vec<LearnEvent>,
    pub frights_survived: u32,
    pub fights_won: u32,
    pub fights_lost: u32,
    pub locked: bool,
    /// The abilities it has and how it came by them (FR-804).
    pub unlocked: BTreeMap<String, UnlockedBy>,
    /// How many times it started each reaction and activity, for training (FR-810).
    pub practice: BTreeMap<String, u32>,
    /// The abilities its parents had, which it unlocks sooner (FR-809).
    pub instincts: BTreeSet<String>,
    /// How far it got toward each ability it watches others use, 0–1 (FR-807).
    pub taught: BTreeMap<String, f32>,
}

impl Learning {
    /// What the learned shift of `what` multiplies its species value by: 1 when the
    /// animal learned nothing of it.
    pub fn factor(&self, what: &Learned) -> f32 {
        1.0 + self.shifts.get(what).copied().unwrap_or(0.0)
    }
}

// ==== Systems ================================================================

/// API-COR-025 Learns from the outcomes recorded since the last think, then lets
/// every learned shift fade by the species' forgetting for `delta_hours` (FR-808). A
/// locked learning drops its outcomes and keeps what it has.
pub fn learn(agent: &mut Agent, species: &Species, delta_hours: f32) {
    let spec = &species.learning;
    let outcomes = std::mem::take(&mut agent.learning.outcomes);
    if agent.learning.locked {
        return;
    }
    for outcome in outcomes {
        for (what, good) in judge(&outcome, species, &mut agent.learning) {
            shift(&mut agent.learning, spec, what.clone(), good);
            push_event(&mut agent.learning, what, good, agent.age_h);
        }
    }
    unlock(agent, species);
    let keep = (1.0 - spec.forget_per_h * delta_hours).max(0.0);
    agent.learning.shifts.retain(|_, value| {
        *value *= keep;
        value.abs() >= SHIFT_EPS
    });
}

/// API-COR-025 Records the start of a reaction: the first of a fright opens the
/// episode with the health and the distance of the danger, the next ones join it.
pub fn note_reaction(agent: &mut Agent, node: &str) {
    practise(agent, node);
    let first = !matches!(agent.state, AgentState::Reacting { .. });
    match &mut agent.learning.fright {
        Some(fright) if !first => fright.reactions.push(node.to_string()),
        _ => {
            let danger_m = agent
                .threat
                .map_or(0.0, |threat| threat.distance(agent.pos));
            agent.learning.fright = Some(Fright {
                reactions: vec![node.to_string()],
                health: agent.health,
                danger_m,
            });
        }
    }
}

/// API-COR-025 Records the end of a fright as the animal calms down, before it
/// forgets where the danger was: unhurt, and with the danger no nearer, it went well.
pub fn note_calm(agent: &mut Agent) {
    let Some(fright) = agent.learning.fright.take() else {
        return;
    };
    let danger_m = agent
        .threat
        .map_or(f32::INFINITY, |threat| threat.distance(agent.pos));
    agent.learning.outcomes.push(Outcome::Fright {
        reactions: fright.reactions,
        hurt: agent.health < fright.health - HURT_EPS,
        kept_away: danger_m >= fright.danger_m,
    });
}

/// API-COR-025 Records the start of an activity, with the health it begins with.
pub fn note_activity(agent: &mut Agent, name: &str) {
    practise(agent, name);
    agent.learning.activity = Some((name.to_string(), agent.health));
}

/// API-COR-025 Records that the activity in course ran to its end, and how much
/// health it cost; `fight` when it had a fight step.
pub fn note_done(agent: &mut Agent, fight: bool) {
    let Some((name, health)) = agent.learning.activity.take() else {
        return;
    };
    agent.learning.outcomes.push(Outcome::Activity {
        name,
        health_lost: (health - agent.health).max(0.0),
        fight,
    });
}

/// API-COR-025 Picks one of `items` by its weight times what the animal learned of
/// it, never one still locked (FR-804); with nothing learned of any and none locked,
/// the plain weighted pick, so an animal that learned nothing draws as one without
/// learning would.
pub fn learned_pick<'a>(
    items: &'a [(String, u8)],
    agent: &mut Agent,
    species: &Species,
) -> Option<&'a String> {
    let learned = &agent.learning;
    let reaction = |name: &String| Learned::Reaction(name.clone());
    let plain = items.iter().all(|(name, _)| {
        !learned.shifts.contains_key(&reaction(name)) && !is_locked(species, agent, name)
    });
    if plain {
        return weighted_pick(items, &mut agent.rng);
    }
    let factors: Vec<f32> = items
        .iter()
        .map(|(name, _)| {
            if is_locked(species, agent, name) {
                0.0
            } else {
                learned.factor(&reaction(name))
            }
        })
        .collect();
    weighted_pick_by(items, &factors, &mut agent.rng)
}

// ==== Helpers ================================================================

/// What an outcome teaches: each value it moves and whether for the better. A fright
/// lived through unhurt with the danger kept away favours its reactions, one that
/// hurt disfavours them, and one in between teaches nothing; an activity that hurt is
/// disfavoured, one that did not favoured; a fight counts as won below
/// `FIGHT_WON_LOSS` of the full health lost. The counts are kept on the way.
fn judge(outcome: &Outcome, species: &Species, learning: &mut Learning) -> Vec<(Learned, bool)> {
    match outcome {
        Outcome::Fright {
            reactions,
            hurt,
            kept_away,
        } => {
            learning.frights_survived += 1;
            let good = match (hurt, kept_away) {
                (true, _) => false,
                (false, true) => true,
                (false, false) => return Vec::new(),
            };
            reactions
                .iter()
                .map(|node| (Learned::Reaction(node.clone()), good))
                .collect()
        }
        Outcome::Activity {
            name,
            health_lost,
            fight,
        } => {
            let good = if *fight {
                let won = *health_lost < FIGHT_WON_LOSS * species.health.max;
                if won {
                    learning.fights_won += 1;
                } else {
                    learning.fights_lost += 1;
                }
                won
            } else {
                *health_lost < HURT_EPS
            };
            vec![(Learned::Activity(name.clone()), good)]
        }
    }
}

/// Counts one more use of `name`, for training (FR-810).
fn practise(agent: &mut Agent, name: &str) {
    *agent.learning.practice.entry(name.to_string()).or_insert(0) += 1;
}

/// Moves the shift of `what` by the species' rate, up or down, within its bound.
fn shift(learning: &mut Learning, spec: &LearningSpec, what: Learned, good: bool) {
    let name = match &what {
        Learned::Reaction(name) | Learned::Activity(name) => name,
    };
    let bound = spec.bounds.get(name).copied().unwrap_or(spec.max_shift);
    let step = if good { spec.rate } else { -spec.rate };
    let value = learning.shifts.entry(what).or_insert(0.0);
    *value = (*value + step).clamp(-bound, bound);
}

/// Keeps `what` among the last outcomes learned, dropping the oldest past
/// `EVENTS_MAX`.
fn push_event(learning: &mut Learning, what: Learned, good: bool, age_h: f32) {
    learning.events.push(LearnEvent { what, good, age_h });
    let extra = learning.events.len().saturating_sub(EVENTS_MAX);
    learning.events.drain(..extra);
}

/// Writes a map whose keys are not strings as a list of pairs, which every format
/// reads, JSON included, and reads it back.
mod as_pairs {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// Writes `map` as a list of its pairs.
    pub(super) fn serialize<K, V, S>(map: &BTreeMap<K, V>, out: S) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        V: Serialize,
        S: Serializer,
    {
        out.collect_seq(map.iter())
    }

    /// Reads a list of pairs back into a map.
    pub(super) fn deserialize<'de, K, V, D>(input: D) -> Result<BTreeMap<K, V>, D::Error>
    where
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Ok(Vec::<(K, V)>::deserialize(input)?.into_iter().collect())
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::rng::Rng;

    const TOLERANCE: f32 = 1e-5;

    /// A species that learns at 0.1 a step, up to ±0.3, and forgets 10% an hour.
    fn learner() -> Species {
        Species {
            learning: LearningSpec {
                rate: 0.1,
                max_shift: 0.3,
                forget_per_h: 0.1,
                ..LearningSpec::default()
            },
            ..Species::default()
        }
    }

    /// The shift `agent` learned of reaction `node`.
    fn reaction_shift(agent: &Agent, node: &str) -> f32 {
        agent.learning.factor(&Learned::Reaction(node.into())) - 1.0
    }

    // ---- frights ------------------------------------------------------------

    /// UT-212 A fright lived through unhurt with the danger kept away favours its
    /// reactions, one that hurt disfavours them, within the species' bound.
    #[test]
    fn a_fright_teaches_its_reactions() {
        let species = learner();
        let mut agent = Agent::calm();
        agent.threat = Some(Vec2::X * 10.0);
        for _ in 0..5 {
            note_reaction(&mut agent, "flee");
            agent.pos = -Vec2::X * 5.0;
            note_calm(&mut agent);
            learn(&mut agent, &species, 0.0);
            agent.pos = Vec2::ZERO;
        }
        assert!((reaction_shift(&agent, "flee") - 0.3).abs() <= TOLERANCE);
        assert_eq!(agent.learning.frights_survived, 5);
        note_reaction(&mut agent, "flee");
        agent.health -= 5.0;
        note_calm(&mut agent);
        learn(&mut agent, &species, 0.0);
        assert!((reaction_shift(&agent, "flee") - 0.2).abs() <= TOLERANCE);
        assert_eq!(agent.learning.events.len(), 6);
    }

    /// UT-213 What is not used fades with game time, and a locked learning learns
    /// nothing new.
    #[test]
    fn learning_fades_and_a_lock_keeps_it() {
        let species = learner();
        let mut agent = Agent::calm();
        agent.learning.outcomes.push(Outcome::Activity {
            name: "drink".into(),
            health_lost: 0.0,
            fight: false,
        });
        learn(&mut agent, &species, 0.0);
        let drink = Learned::Activity("drink".into());
        assert!((agent.learning.factor(&drink) - 1.1).abs() <= TOLERANCE);
        learn(&mut agent, &species, 5.0);
        assert!((agent.learning.factor(&drink) - 1.05).abs() <= TOLERANCE);
        agent.learning.locked = true;
        agent.learning.outcomes.push(Outcome::Activity {
            name: "drink".into(),
            health_lost: 0.0,
            fight: false,
        });
        learn(&mut agent, &species, 0.0);
        assert!((agent.learning.factor(&drink) - 1.05).abs() <= TOLERANCE);
    }

    // ---- activities ---------------------------------------------------------

    /// UT-214 A fight lost past `FIGHT_WON_LOSS` of the health is disfavoured and
    /// counted as lost; one won with little lost is favoured.
    #[test]
    fn a_fight_is_won_or_lost_by_the_health_it_cost() {
        let species = learner();
        let mut agent = Agent::calm();
        note_activity(&mut agent, "fight");
        agent.health -= species.health.max * FIGHT_WON_LOSS * 2.0;
        note_done(&mut agent, true);
        learn(&mut agent, &species, 0.0);
        assert_eq!(agent.learning.fights_lost, 1);
        let fight = Learned::Activity("fight".into());
        assert!(agent.learning.factor(&fight) < 1.0);
        note_activity(&mut agent, "fight");
        note_done(&mut agent, true);
        learn(&mut agent, &species, 0.0);
        assert_eq!(agent.learning.fights_won, 1);
    }

    // ---- saving -------------------------------------------------------------

    /// UT-222 What an animal learned writes and reads back through a file format,
    /// the fright in course left out (FR-806).
    #[test]
    fn learning_saves_and_loads() {
        let mut learning = Learning::default();
        learning
            .shifts
            .insert(Learned::Activity("drink".into()), -0.25);
        learning.unlocked.insert("dodge".into(), UnlockedBy::Taught);
        learning.fright = Some(Fright {
            reactions: vec!["flee".into()],
            health: 1.0,
            danger_m: 2.0,
        });
        let text = ron::to_string(&learning).expect("the learning writes");
        let back: Learning = ron::from_str(&text).expect("the learning reads");
        assert_eq!(back.shifts, learning.shifts);
        assert_eq!(back.unlocked, learning.unlocked);
        assert_eq!(back.fright, None);
    }

    // ---- learned_pick -------------------------------------------------------

    /// UT-215 With nothing learned the pick draws as the plain weighted pick, and a
    /// reaction learned up is picked more often than its weight says.
    #[test]
    fn a_learned_reaction_is_picked_more() {
        let items = vec![("freeze".to_string(), 50), ("flee".to_string(), 50)];
        let mut agent = Agent::calm();
        let mut plain = Rng::seed(agent.seed);
        agent.rng = plain.clone();
        for _ in 0..20 {
            assert_eq!(
                learned_pick(&items, &mut agent, &Species::default()),
                weighted_pick(&items, &mut plain)
            );
        }
        agent
            .learning
            .shifts
            .insert(Learned::Reaction("flee".into()), 0.5);
        let flees = (0..10_000)
            .filter(|_| {
                learned_pick(&items, &mut agent, &Species::default()).is_some_and(|n| n == "flee")
            })
            .count();
        // 1.5 against 1.0: three in five
        assert!((5_700..6_300).contains(&flees), "{flees}");
    }
}
