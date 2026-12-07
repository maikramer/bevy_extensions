//! MOD-069 The social layer of a social species such as the human (FR-901, FR-902,
//! FR-907, FR-909, FR-910): what each one thinks of the others it has met and of the
//! player, how it meets a stranger, and how acts such as killing weigh on it. A species
//! without `social` in its file keeps none of this.
use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::agent::needs::{NEED_MAX, NEED_MIN};
use crate::agent::{Agent, AgentState};
use crate::conflict::{answer_challenge, go_for};
use crate::factions::{Stance, way_named};
use crate::model::{Meaning, Need, Outsiders, Species, Trait};
use crate::sim::{EffectKind, Outbox};
use crate::world::{Bearing, Neighbour, WorldView};

// ==== Config =================================================================

/// What each act between two humans does to the opinion of the one it was done to:
/// trust, then hostility (FR-902).
const TALKED: (f32, f32) = (4.0, -2.0);
const TRADED: (f32, f32) = (8.0, -4.0);
const TAUGHT: (f32, f32) = (3.0, 0.0);
const FED: (f32, f32) = (10.0, -5.0);
/// How near a mark of a hostile faction frightens a human, in metres, and how much
/// fear per second it adds (FR-905).
const TRESPASS_M: f32 = 10.0;
const TRESPASS_FEAR_PER_S: f32 = 2.0;
const ATTACKED: (f32, f32) = (-20.0, 30.0);
/// What the player's acts do to a human's opinion of the player (FR-907).
const HELPED_BY_PLAYER: (f32, f32) = (15.0, -10.0);
const HURT_BY_PLAYER: (f32, f32) = (-30.0, 40.0);
/// The trust above which an attack is a betrayal, which loses all trust and doubles
/// the hostility.
const BETRAYAL_TRUST: f32 = 50.0;
/// The most others one human keeps relations with (Q12); the least known is forgotten
/// first.
const KNOWN_MAX: usize = 50;
/// How long a calm stranger is watched before it is talked to, in seconds (FR-909).
const WATCH_S: f32 = 3.0;
/// How strongly the acts weigh on a human of no emotional strength, in distress
/// (FR-910): killing, and hurting one it trusts.
const KILLED_SHAKE: f32 = 60.0;
const HURT_FRIEND_SHAKE: f32 = 20.0;
/// The share of the distress an act adds to fear too.
const SHAKE_FEAR_SHARE: f32 = 0.5;
/// How much hunger a kill eaten takes away, for a way of life that eats its kills.
const KILL_MEAL: f32 = 60.0;
/// How long a human remembers striking another, to know whether it killed it, in
/// seconds.
const STRUCK_S: f32 = 10.0;

// ==== Social =================================================================

/// TYP-28 One human's opinion of another, or of the player: trust and hostility,
/// each 0–100, both fading toward 0 when nothing happens.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Relation {
    pub trust: f32,
    pub hostility: f32,
}

/// TYP-28 What one human did to another, as the other takes it (FR-902).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SocialAct {
    Talked,
    Traded,
    Taught,
    Attacked,
    /// Shared food with it (FR-905).
    Fed,
}

/// TYP-28 What the player did to a human, which the game says (FR-907).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerAct {
    Helped,
    Hurt,
}

/// TYP-28 An act that weighs on the one who does it (FR-910).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Act {
    Killed,
    HurtFriend,
}

/// TYP-28 The social side of one human: the circle it knows with its opinion of each
/// (FR-902, FR-909), its opinion of the player (FR-907), the strangers it is watching
/// and for how long, the ones it struck lately, and how many times it did each act
/// that weighs on it (FR-910).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Social {
    pub known: BTreeMap<u32, Relation>,
    pub player: Relation,
    pub watching: BTreeMap<u32, f32>,
    pub struck: BTreeMap<u32, f32>,
    pub acts: BTreeMap<Act, u32>,
    /// The faction it belongs to, as the last faction update left it (FR-903), and
    /// that faction's way of life (FR-911).
    pub faction: Option<u32>,
    pub way: Option<String>,
}

impl Social {
    /// Whether this human trusts `other` past a betrayal's worth.
    pub fn trusts(&self, other: u32) -> bool {
        self.known
            .get(&other)
            .is_some_and(|relation| relation.trust > BETRAYAL_TRUST)
    }
}

// ==== Systems ================================================================

/// API-COR-029 The social think of a human for `dt` seconds of `delta_hours` game
/// hours: its opinions fade, it learns whether one it struck lately is gone (killed),
/// and it meets the strangers near it (FR-909). Nothing for a species that is not
/// social.
pub fn think_social(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    dt: f32,
    delta_hours: f32,
    out: &mut Outbox,
) {
    let Some(social) = &species.social else {
        return;
    };
    let fade = social.fade_per_h * delta_hours;
    for relation in agent
        .social
        .known
        .values_mut()
        .chain([&mut agent.social.player])
    {
        relation.trust = (relation.trust - fade).max(0.0);
        relation.hostility = (relation.hostility - fade).max(0.0);
    }
    let alive = |id: u32| {
        view.neighbours(agent.pos, f32::INFINITY)
            .iter()
            .any(|n| n.id == id)
    };
    let killed: Vec<u32> = agent
        .social
        .struck
        .keys()
        .copied()
        .filter(|&id| !alive(id))
        .collect();
    let way = way_named(species, agent.social.way.as_deref());
    let (shake, eats) = way.map_or((1.0, false), |w| (w.shake, w.eats_kills));
    for id in killed {
        agent.social.struck.remove(&id);
        feel_act(agent, Act::Killed, shake);
        if eats {
            agent.needs[Need::Hunger] = (agent.needs[Need::Hunger] - KILL_MEAL).max(NEED_MIN);
        }
    }
    agent.social.struck.retain(|_, secs| {
        *secs += dt;
        *secs < STRUCK_S
    });
    // a fight over, the rival is let go, or the human would meet no one again
    if agent.state == AgentState::Choosing {
        agent.rival = None;
    }
    meet_strangers(agent, species, view, social.strangers_m, dt, out);
    trespass(agent, species, view, dt);
}

/// API-COR-029 What `act` of `other` does to `agent`'s opinion of it: it gets to know
/// `other` if it did not, and an attack by one it trusted is a betrayal.
pub fn note_act(agent: &mut Agent, other: u32, act: SocialAct) {
    let betrayed = act == SocialAct::Attacked && agent.social.trusts(other);
    let relation = know(agent, other);
    let (trust, hostility) = match act {
        SocialAct::Talked => TALKED,
        SocialAct::Traded => TRADED,
        SocialAct::Taught => TAUGHT,
        SocialAct::Fed => FED,
        SocialAct::Attacked => ATTACKED,
    };
    shift(relation, trust, hostility);
    if betrayed {
        relation.trust = 0.0;
        relation.hostility = (relation.hostility * 2.0).min(NEED_MAX);
    }
}

/// API-COR-029 What an act of the player does to `agent`'s opinion of it (FR-907),
/// which the game reads as its reputation.
pub fn note_player(agent: &mut Agent, act: PlayerAct) {
    let (trust, hostility) = match act {
        PlayerAct::Helped => HELPED_BY_PLAYER,
        PlayerAct::Hurt => HURT_BY_PLAYER,
    };
    shift(&mut agent.social.player, trust, hostility);
}

/// API-COR-029 Records that `agent` struck `target` in a fight: hurting one it
/// trusts weighs on it now, and killing it does once it is gone (FR-910), each as its
/// faction's way of life says.
pub fn note_strike(agent: &mut Agent, species: &Species, target: u32) {
    if agent.social.trusts(target) {
        let way = way_named(species, agent.social.way.as_deref());
        feel_act(agent, Act::HurtFriend, way.map_or(1.0, |w| w.shake));
    }
    agent.social.struck.insert(target, 0.0);
}

/// API-COR-029 The human `agent` knows within `radius` metres that it trusts most,
/// among those it is no more hostile to than it trusts, so one it knows but has
/// grown indifferent to can still be sought out; `None` when there is none.
pub fn friend_near<'a>(
    agent: &Agent,
    view: &'a dyn WorldView,
    radius: f32,
) -> Option<&'a Neighbour> {
    view.neighbours(agent.pos, radius)
        .into_iter()
        .filter(|n| n.id != agent.id)
        .filter_map(|n| {
            let relation = agent.social.known.get(&n.id)?;
            let warmth = relation.trust - relation.hostility;
            (warmth >= 0.0).then_some((n, warmth))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.id.cmp(&a.0.id)))
        .map(|(n, _)| n)
}

// ==== Helpers ================================================================

/// Meets the strangers of its species within `radius` (FR-909), reading how each
/// acts: one that fights is answered as a challenge, fought or fled by the human's
/// will (ALG-11); a calm one, once watched for `WATCH_S`, is talked to and joins the
/// circle, and knows the human back; one that is upset is only watched. A human that
/// is itself reacting or fighting meets no one.
fn meet_strangers(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    radius: f32,
    dt: f32,
    out: &mut Outbox,
) {
    if matches!(agent.state, AgentState::Reacting { .. }) || agent.rival.is_some() {
        return;
    }
    let own = agent.social.faction;
    let way = way_named(species, agent.social.way.as_deref());
    let attacks = way.is_some_and(|w| w.outsiders == Outsiders::Attack);
    let talks = way.is_none_or(|w| w.talks);
    // a way of life that attacks outsiders takes every one outside the faction as a
    // foe; any other, the members of a faction hostile to its own (FR-905, FR-911)
    let enemy = |n: &Neighbour| {
        if attacks {
            return own.is_some() && n.faction != own;
        }
        own.zip(n.faction).is_some_and(|(a, b)| {
            view.factions()
                .is_some_and(|f| f.stance(a, b) == Stance::Hostile)
        })
    };
    // a member of a hostile faction is met as one that fights, known or not (FR-905)
    let strangers: Vec<(u32, Vec2, Bearing)> = view
        .neighbours(agent.pos, radius)
        .into_iter()
        .filter(|n| n.id != agent.id && n.species == agent.species)
        .filter(|n| !agent.social.known.contains_key(&n.id) || enemy(n))
        .map(|n| {
            (
                n.id,
                n.pos,
                if enemy(n) {
                    Bearing::Hostile
                } else {
                    n.bearing
                },
            )
        })
        .collect();
    agent
        .social
        .watching
        .retain(|id, _| strangers.iter().any(|(s, ..)| s == id));
    for (id, pos, bearing) in strangers {
        match bearing {
            Bearing::Hostile => {
                agent.social.watching.remove(&id);
                know(agent, id).hostility = ATTACKED.1;
                // a way of life that attacks outsiders goes for them; any other fights
                // back or flees by the human's will (ALG-11)
                if !(attacks && go_for(agent, species, id, pos)) {
                    answer_challenge(agent, species, id, pos);
                }
                return;
            }
            Bearing::Upset => {
                *agent.social.watching.entry(id).or_insert(0.0) += dt;
            }
            Bearing::Calm => {
                let watched = agent.social.watching.entry(id).or_insert(0.0);
                *watched += dt;
                if *watched >= WATCH_S && talks {
                    agent.social.watching.remove(&id);
                    note_act(agent, id, SocialAct::Talked);
                    let talk = EffectKind::Social {
                        target: id,
                        act: SocialAct::Talked,
                    };
                    out.push(agent.id, talk);
                }
            }
        }
    }
}

/// Frightens a human standing within `TRESPASS_M` of a territory mark left by a
/// faction hostile to its own, or by any other faction when its way of life attacks
/// outsiders (FR-905).
fn trespass(agent: &mut Agent, species: &Species, view: &dyn WorldView, dt: f32) {
    let Some(own) = agent.social.faction else {
        return;
    };
    let attacks = way_named(species, agent.social.way.as_deref())
        .is_some_and(|w| w.outsiders == Outsiders::Attack);
    let foreign = view
        .marks_near(agent.pos, TRESPASS_M)
        .into_iter()
        .any(|mark| {
            mark.meaning == Meaning::Territory
                && mark.faction.is_some_and(|theirs| {
                    theirs != own
                        && (attacks
                            || view
                                .factions()
                                .is_some_and(|f| f.stance(own, theirs) == Stance::Hostile))
                })
        });
    if foreign {
        agent.fear = (agent.fear + TRESPASS_FEAR_PER_S * dt).min(NEED_MAX);
    }
}

/// The relation of `agent` to `other`, a new one at 0 when it did not know it; past
/// `KNOWN_MAX` the least known other is forgotten first.
fn know(agent: &mut Agent, other: u32) -> &mut Relation {
    let known = &mut agent.social.known;
    if !known.contains_key(&other) && known.len() >= KNOWN_MAX {
        let least = known
            .iter()
            .min_by(|a, b| {
                let weight = |r: &Relation| r.trust + r.hostility;
                weight(a.1).total_cmp(&weight(b.1))
            })
            .map(|(&id, _)| id);
        if let Some(least) = least {
            known.remove(&least);
        }
    }
    known.entry(other).or_default()
}

/// Moves a relation by `trust` and `hostility`, each kept within 0–100.
fn shift(relation: &mut Relation, trust: f32, hostility: f32) {
    relation.trust = (relation.trust + trust).clamp(NEED_MIN, NEED_MAX);
    relation.hostility = (relation.hostility + hostility).clamp(NEED_MIN, NEED_MAX);
}

/// Weighs `act` on the one who did it (FR-910): distress, and half as much fear, by
/// how weak its emotional strength (resolve) is, numbed by each time it did it before
/// at the rate its aggression sets, so one with no aggression never gets used to it,
/// times `way_k`, what its faction's way of life makes of it.
fn feel_act(agent: &mut Agent, act: Act, way_k: f32) {
    let base = match act {
        Act::Killed => KILLED_SHAKE,
        Act::HurtFriend => HURT_FRIEND_SHAKE,
    };
    let done = agent.social.acts.entry(act).or_insert(0);
    let before = *done as f32;
    *done += 1;
    let weak = 1.0 - f32::from(agent.traits[Trait::Resolve]) / 100.0;
    let numbing = f32::from(agent.traits[Trait::Aggro]) / 100.0;
    let shake = base * weak / (1.0 + before * numbing) * way_k;
    agent.needs[Need::Distress] = (agent.needs[Need::Distress] + shake).min(NEED_MAX);
    agent.fear = (agent.fear + shake * SHAKE_FEAR_SHARE).min(NEED_MAX);
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SocialSpec;
    use crate::world::{Clock, Env};

    const TOLERANCE: f32 = 1e-4;

    /// A social species that meets strangers within 10 m and forgets 1 point an hour.
    fn humans() -> Species {
        Species {
            species: "test".into(),
            social: Some(SocialSpec {
                strangers_m: 10.0,
                fade_per_h: 1.0,
                ..SocialSpec::default()
            }),
            ..Species::default()
        }
    }

    /// A world at noon with one other human, id 7, at `pos`, bearing itself so.
    fn with_other(pos: Vec2, bearing: Bearing) -> Env {
        let mut other = Agent::calm();
        other.id = 7;
        other.pos = pos;
        let mut seen = Neighbour::of(&other);
        seen.bearing = bearing;
        Env {
            neighbours: vec![seen],
            ..Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            })
        }
    }

    // ---- note_act -----------------------------------------------------------

    /// UT-224 Talking and trading build trust, an attack builds hostility, and an
    /// attack by one trusted past the betrayal line loses all trust.
    #[test]
    fn acts_between_humans_move_their_opinions() {
        let mut agent = Agent::calm();
        for _ in 0..10 {
            note_act(&mut agent, 3, SocialAct::Traded);
        }
        assert!(agent.social.trusts(3));
        note_act(&mut agent, 3, SocialAct::Attacked);
        let relation = agent.social.known[&3];
        assert!(relation.trust.abs() <= TOLERANCE && relation.hostility > ATTACKED.1);
        note_player(&mut agent, PlayerAct::Hurt);
        assert!(agent.social.player.hostility > 0.0);
    }

    // ---- strangers ----------------------------------------------------------

    /// UT-225 A calm stranger is watched, then talked to and known, and knows back;
    /// an upset one is only watched; a far one is not met.
    #[test]
    fn a_calm_stranger_is_watched_then_talked_to() {
        let species = humans();
        let mut agent = Agent::calm();
        agent.species = "test".into();
        let mut out = Outbox::default();
        let calm = with_other(Vec2::X * 5.0, Bearing::Calm);
        think_social(&mut agent, &species, &calm, WATCH_S / 2.0, 0.0, &mut out);
        assert!(agent.social.known.is_empty());
        think_social(&mut agent, &species, &calm, WATCH_S, 0.0, &mut out);
        assert!(agent.social.known.contains_key(&7));
        assert_eq!(out.effects.len(), 1);
        let mut wary = Agent::calm();
        wary.species = "test".into();
        let upset = with_other(Vec2::X * 5.0, Bearing::Upset);
        think_social(&mut wary, &species, &upset, WATCH_S * 3.0, 0.0, &mut out);
        assert!(wary.social.known.is_empty() && wary.social.watching.contains_key(&7));
        let far = with_other(Vec2::X * 50.0, Bearing::Calm);
        think_social(&mut wary, &species, &far, WATCH_S * 3.0, 0.0, &mut out);
        assert!(wary.social.watching.is_empty());
    }

    /// UT-226 A stranger that fights is answered as a challenge: the human takes it as
    /// its rival and its threat, and is hostile to it.
    #[test]
    fn a_fighting_stranger_is_answered() {
        let species = humans();
        let mut agent = Agent::calm();
        agent.species = "test".into();
        let mut out = Outbox::default();
        let hostile = with_other(Vec2::X * 5.0, Bearing::Hostile);
        think_social(&mut agent, &species, &hostile, 0.1, 0.0, &mut out);
        assert_eq!(agent.rival, Some(7));
        assert!(agent.social.known[&7].hostility > 0.0);
    }

    // ---- feel_act -----------------------------------------------------------

    /// UT-227 Killing weighs by how weak the resolve is; repeating it numbs one with
    /// aggression and never one without.
    #[test]
    fn killing_shakes_by_resolve_and_numbs_by_aggression() {
        let shakes = |resolve: u8, aggro: u8| {
            let mut agent = Agent::calm();
            agent.traits[Trait::Resolve] = resolve;
            agent.traits[Trait::Aggro] = aggro;
            let mut steps = Vec::new();
            for _ in 0..3 {
                // from no distress each time, so the 100 ceiling never cuts a shake
                agent.needs[Need::Distress] = 0.0;
                feel_act(&mut agent, Act::Killed, 1.0);
                steps.push(agent.needs[Need::Distress]);
            }
            steps
        };
        let soft = shakes(0, 0);
        assert!((soft[0] - KILLED_SHAKE).abs() <= TOLERANCE);
        assert!((soft[1] - soft[0]).abs() <= TOLERANCE, "{soft:?}");
        let hard = shakes(100, 0);
        assert!(hard[0].abs() <= TOLERANCE);
        let numbing = shakes(0, 100);
        assert!(numbing[2] < numbing[0] / 2.0, "{numbing:?}");
    }

    /// UT-237 A member of a way of life that eats its kills is fed by a kill and not
    /// shaken by it, as its way's shake of 0 says.
    #[test]
    fn a_cannibal_eats_its_kill_unshaken() {
        let mut species = humans();
        if let Some(social) = species.social.as_mut() {
            social.ways = vec![crate::model::Way {
                name: "cannibals".into(),
                when: crate::model::WayWhen::default(),
                outsiders: Outsiders::Attack,
                talks: false,
                eats_kills: true,
                shake: 0.0,
            }];
        }
        let mut agent = Agent::calm();
        agent.species = "test".into();
        agent.social.way = Some("cannibals".into());
        agent.needs[Need::Hunger] = 80.0;
        note_strike(&mut agent, &species, 7);
        let gone = Env::new(Clock {
            hour: 12.0,
            secs_per_game_hour: 60.0,
        });
        think_social(
            &mut agent,
            &species,
            &gone,
            0.1,
            0.0,
            &mut Outbox::default(),
        );
        assert!(agent.needs[Need::Hunger] < 80.0 - KILL_MEAL + TOLERANCE);
        assert!(agent.needs[Need::Distress].abs() <= TOLERANCE);
    }

    /// UT-241 A territory mark of a hostile faction frightens a human standing near it,
    /// and one of a neutral faction does not (FR-905).
    #[test]
    fn a_hostile_territory_frightens() {
        use crate::factions::Faction;
        use crate::model::MarkKind;
        use crate::world::ScentMark;

        let species = humans();
        let mut env = Env::new(Clock {
            hour: 12.0,
            secs_per_game_hour: 60.0,
        });
        env.marks.push(ScentMark {
            species: "test".into(),
            faction: Some(2),
            kind: MarkKind::Sign,
            meaning: Meaning::Territory,
            pos: Vec2::X,
            age_h: 0.0,
            lasts_h: 10.0,
        });
        for id in [1, 2] {
            env.factions.list.push(Faction {
                id,
                ..Faction::default()
            });
        }
        let mut agent = Agent::calm();
        agent.social.faction = Some(1);
        trespass(&mut agent, &species, &env, 1.0);
        assert!(agent.fear.abs() <= TOLERANCE);
        env.factions.force(1, 2, Some(Stance::Hostile));
        trespass(&mut agent, &species, &env, 1.0);
        assert!(agent.fear > 0.0);
    }

    /// UT-228 A human that struck another learns it killed it once that one is gone,
    /// and a struck one still about is no kill.
    #[test]
    fn a_strike_whose_target_is_gone_is_a_kill() {
        let species = humans();
        let mut agent = Agent::calm();
        agent.species = "test".into();
        note_strike(&mut agent, &species, 7);
        let mut out = Outbox::default();
        let still_there = with_other(Vec2::X * 50.0, Bearing::Calm);
        think_social(&mut agent, &species, &still_there, 0.1, 0.0, &mut out);
        assert!(agent.social.acts.is_empty());
        let gone = Env::new(Clock {
            hour: 12.0,
            secs_per_game_hour: 60.0,
        });
        think_social(&mut agent, &species, &gone, 0.1, 0.0, &mut out);
        assert_eq!(agent.social.acts.get(&Act::Killed), Some(&1));
    }
}
