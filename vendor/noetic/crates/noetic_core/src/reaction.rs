//! How an animal reacts to danger: once fear passes the threshold it walks its species'
//! reaction graph, one weighted branch at a time (ALG-06).
use glam::Vec2;

use crate::agent::{Agent, AgentState};
use crate::ext::ExtRegistry;
use crate::learning::{learned_pick, note_calm, note_reaction};
use crate::model::{FleeTarget, Reaction, Shelter, Species, Trait};
use crate::sim::{EffectKind, Outbox};
use crate::social::herd_leader;
use crate::world::{FeatureKind, WorldView};

// ==== Config =================================================================

/// What a freeze lasts, as a share of its seconds, in an animal with no fear now
/// (ALG-06); fear shortens it, so fearful animals flee sooner.
const FREEZE_CALM_FACTOR: f32 = 1.4;
/// What a fear of 100 takes off that share.
const FREEZE_FEAR_FACTOR: f32 = 0.8;
/// How long a sniff of the air lasts, in seconds (from the prototype).
const SNIFF_AIR_S: f32 = 1.2;
/// How long an alarm lasts: a thump, a raised tail, a chirp.
const ALARM_S: f32 = 0.5;
/// The longest a flight lasts; it ends sooner once the shelter is reached.
const FLEE_MAX_S: f32 = 9.0;
/// How far a flight goes when there is no shelter to run to, in metres.
const FLEE_AWAY_M: f32 = 28.0;
/// How far a fleeing animal looks for shelter, in metres.
const FLEE_SHELTER_SEARCH_M: f32 = 60.0;
/// How close to a shelter an animal must be to hide inside it, in metres.
const HIDE_REACH_M: f32 = 1.5;
/// How long an animal hides inside a shelter with no fear trait, in seconds.
const HIDE_IN_SHELTER_S: f32 = 8.0;
/// Seconds of hiding added per point of the fear trait.
const HIDE_PER_FEAR_TRAIT_S: f32 = 0.25;
/// How long an animal with no shelter at hand crouches where it is.
const HIDE_OUTSIDE_S: f32 = 3.0;
/// How long a charge lasts.
const CHARGE_S: f32 = 2.4;
/// How long a custom reaction no game registered waits: the editor's, which has no
/// game code to run (IF-06).
const CUSTOM_S: f32 = 0.5;

// ==== Systems ================================================================

/// API-COR-006 The threat branch of one think (ALG-06): an animal that is not reacting
/// starts a first reaction once its fear passes the threshold; one whose reaction is
/// over takes the next branch by weight, keeps the last reaction while it is still
/// afraid, and goes back to choosing once calm, forgetting where the danger was. An
/// unknown node also ends the reaction.
/// An alarm it raises goes to `out` (PRC-09), and a custom reaction lasts as long as
/// the action registered for it in `ext` says.
pub fn threat_branch(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
    out: &mut Outbox,
) {
    let threshold = species.needs.fear_threshold;
    match &agent.state {
        AgentState::Reacting { t_left, .. } if *t_left > 0.0 => {}
        AgentState::Reacting { node, .. } => {
            let node = node.clone();
            let Some(reaction) = species.brain.threat.reactions.get(&node) else {
                agent.state = AgentState::Choosing;
                return;
            };
            match learned_pick(&reaction.next, agent, species) {
                Some(next) => start_reaction(agent, species, view, ext, out, &next.clone()),
                None if agent.fear > threshold => {
                    start_reaction(agent, species, view, ext, out, &node);
                }
                None => {
                    note_calm(agent);
                    // calm again: an old danger must not steer the next flight or charge
                    agent.threat = None;
                    agent.state = AgentState::Choosing;
                }
            }
        }
        AgentState::Choosing | AgentState::InActivity { .. } if agent.fear > threshold => {
            if let Some(first) = learned_pick(&species.brain.threat.first, agent, species) {
                start_reaction(agent, species, view, ext, out, &first.clone());
            }
        }
        AgentState::Choosing | AgentState::InActivity { .. } | AgentState::Dead => {}
    }
}

/// The act of a reacting animal for `dt` seconds (step 2 of API-COR-021): a flight or a
/// charge sets the goal of the body on its first run, as a custom reaction's action in
/// `ext` may, and the reaction counts its time down; reaching the goal ends it early.
pub(crate) fn react(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
    dt: f32,
) {
    let Some(reaction) = current_reaction(agent, species).cloned() else {
        return;
    };
    if agent.goal.is_none() {
        agent.goal = match reaction {
            Reaction::Flee { to } => Some(flee_goal(agent, species, view, to)),
            Reaction::TakeOff => Some(flee_goal(agent, species, view, FleeTarget::Tree)),
            Reaction::Charge => agent.threat,
            Reaction::Custom(name) => ext.action(&name).and_then(|a| a.goal(agent, view)),
            _ => None,
        };
    }
    let arrived = agent
        .goal
        .is_some_and(|goal| goal.distance(agent.pos) <= HIDE_REACH_M / 2.0);
    if let AgentState::Reacting { t_left, .. } = &mut agent.state {
        *t_left = if arrived { 0.0 } else { *t_left - dt };
    }
}

/// Whether the animal is running from danger or at it now: in a flight, a take-off or
/// a charge, which go at the flee speed.
pub(crate) fn is_fleeing(agent: &Agent, species: &Species) -> bool {
    matches!(
        current_reaction(agent, species),
        Some(Reaction::Flee { .. } | Reaction::TakeOff | Reaction::Charge)
    )
}

// ==== Helpers ================================================================

/// Puts the animal at reaction `node` with its duration (ALG-06, or the action of
/// `ext` for a custom one) and no goal yet, and
/// queues the alarm of an alarm node in `out`, with the danger it warns of; an unknown
/// node sends it back to choosing.
fn start_reaction(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
    out: &mut Outbox,
    node: &str,
) {
    agent.goal = None;
    // the first reaction of a fright marks the spot; the ones it leads to do not
    if !matches!(agent.state, AgentState::Reacting { .. }) {
        agent.memory.scare(agent.pos);
    }
    let Some(reaction) = species.brain.threat.reactions.get(node) else {
        agent.state = AgentState::Choosing;
        return;
    };
    note_reaction(agent, node);
    if let Reaction::Alarm(kind) = reaction.do_ {
        // an animal that raises an alarm without having seen the danger warns of itself
        let alarm = EffectKind::Alarm {
            kind,
            pos: agent.pos,
            species: agent.species.clone(),
            threat: agent.threat.unwrap_or(agent.pos),
            faction: agent.social.faction,
        };
        out.push(agent.id, alarm);
    }
    let t_left = match &reaction.do_ {
        Reaction::Freeze { secs } => {
            secs * (FREEZE_CALM_FACTOR - agent.fear / 100.0 * FREEZE_FEAR_FACTOR)
        }
        Reaction::SniffAir => SNIFF_AIR_S,
        Reaction::Alarm(_) => ALARM_S,
        Reaction::Flee { .. } | Reaction::TakeOff => FLEE_MAX_S,
        Reaction::Charge => CHARGE_S,
        Reaction::Hide => {
            let shelter = shelter_kind(species.shelter);
            if view.nearest(shelter, agent.pos, HIDE_REACH_M).is_some() {
                HIDE_IN_SHELTER_S + f32::from(agent.traits[Trait::Fear]) * HIDE_PER_FEAR_TRAIT_S
            } else {
                HIDE_OUTSIDE_S
            }
        }
        // the game's code may answer anything, and a negative or NaN time counts as 0
        Reaction::Custom(name) => ext
            .action(name)
            .map_or(CUSTOM_S, |a| a.secs(agent, view).max(0.0)),
    };
    agent.state = AgentState::Reacting {
        node: node.to_string(),
        t_left,
    };
}

/// The reaction the animal is in now; `None` when it is not reacting or its node is
/// gone from the species.
fn current_reaction<'a>(agent: &Agent, species: &'a Species) -> Option<&'a Reaction> {
    let AgentState::Reacting { node, .. } = &agent.state else {
        return None;
    };
    species.brain.threat.reactions.get(node).map(|r| &r.do_)
}

/// Where a flight to `to` goes: the nearest place of that kind, or straight away from
/// the threat when there is none at hand or the flight is `Away`. A member of a herd
/// runs the way its leader runs from the threat, side by side with it (FR-505).
fn flee_goal(agent: &Agent, species: &Species, view: &dyn WorldView, to: FleeTarget) -> Vec2 {
    let kind = match to {
        FleeTarget::Shelter => Some(shelter_kind(species.shelter)),
        FleeTarget::Burrow => Some(FeatureKind::Burrow),
        FleeTarget::Bush => Some(FeatureKind::Bush),
        FleeTarget::Tree => Some(FeatureKind::Tree),
        FleeTarget::Away => None,
    };
    if let Some(place) = kind.and_then(|k| view.nearest(k, agent.pos, FLEE_SHELTER_SEARCH_M)) {
        return place;
    }
    // a herd running each its own way from the danger would scatter, and a member
    // between the danger and the others would run at it; with no threat known an
    // animal runs on the way it faces
    let from = herd_leader(agent, species, view).unwrap_or(agent.pos);
    let away = agent
        .threat
        .map(|threat| (from - threat).normalize_or(agent.heading))
        .unwrap_or(agent.heading);
    agent.pos + away * FLEE_AWAY_M
}

/// The kind of place that is the shelter of a species.
pub(crate) fn shelter_kind(shelter: Shelter) -> FeatureKind {
    match shelter {
        Shelter::Burrow => FeatureKind::Burrow,
        Shelter::Bush => FeatureKind::Bush,
        Shelter::Tree => FeatureKind::Tree,
        Shelter::Home => FeatureKind::Home,
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::model::{AlarmKind, GroupKind, ReactionNode, ThreatBranch};
    use crate::world::{Clock, Env, Feature, Neighbour};

    const TOLERANCE: f32 = 1e-4;
    const FREEZE_S: f32 = 2.0;
    /// A world with nothing in it, at noon.
    const NOWHERE: Clock = Clock {
        hour: 12.0,
        secs_per_game_hour: 60.0,
    };

    /// A species that freezes first, then flees to its burrow and hides there.
    fn freezer() -> Species {
        let mut species = Species::diurnal(0.0);
        let node = |do_, next: &[&str]| ReactionNode {
            do_,
            next: next.iter().map(|n| (n.to_string(), 100)).collect(),
        };
        species.brain.threat = ThreatBranch {
            first: vec![("freeze".to_string(), 100)],
            reactions: BTreeMap::from([
                (
                    "freeze".to_string(),
                    node(Reaction::Freeze { secs: FREEZE_S }, &["flee"]),
                ),
                (
                    "flee".to_string(),
                    node(
                        Reaction::Flee {
                            to: FleeTarget::Shelter,
                        },
                        &["hide"],
                    ),
                ),
                ("hide".to_string(), node(Reaction::Hide, &[])),
            ]),
        };
        species
    }

    /// The node the animal reacts at, if it reacts.
    fn node_of(agent: &Agent) -> Option<&str> {
        match &agent.state {
            AgentState::Reacting { node, .. } => Some(node),
            _ => None,
        }
    }

    // ---- threat_branch ------------------------------------------------------

    /// UT-083 Fear above the threshold starts the first reaction, and below it the
    /// animal goes on with what it was doing.
    #[test]
    fn fear_past_the_threshold_starts_a_reaction() {
        let species = freezer();
        let mut agent = Agent::calm();
        agent.fear = species.needs.fear_threshold - 1.0;
        threat_branch(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut Outbox::default(),
        );
        assert_eq!(agent.state, AgentState::Choosing);
        agent.fear = species.needs.fear_threshold + 1.0;
        threat_branch(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut Outbox::default(),
        );
        assert_eq!(node_of(&agent), Some("freeze"));
    }

    /// UT-084 A reaction that is over takes the next branch; at the end of the graph
    /// the animal keeps the last reaction while afraid, and once calm chooses again and
    /// forgets where the danger was.
    #[test]
    fn the_graph_is_walked_to_its_end() {
        let species = freezer();
        let mut agent = Agent::calm();
        agent.fear = species.needs.fear_threshold + 1.0;
        for node in ["freeze", "flee", "hide", "hide"] {
            threat_branch(
                &mut agent,
                &species,
                &NOWHERE,
                &ExtRegistry::default(),
                &mut Outbox::default(),
            );
            assert_eq!(node_of(&agent), Some(node));
            if let AgentState::Reacting { t_left, .. } = &mut agent.state {
                *t_left = 0.0;
            }
        }
        agent.fear = 0.0;
        agent.threat = Some(Vec2::X);
        threat_branch(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut Outbox::default(),
        );
        assert_eq!((&agent.state, agent.threat), (&AgentState::Choosing, None));
    }

    /// UT-085 A fearful animal freezes for less time than a calmer one.
    #[test]
    fn fear_shortens_a_freeze() {
        let species = freezer();
        let mut agent = Agent::calm();
        agent.fear = 100.0;
        start_reaction(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut Outbox::default(),
            "freeze",
        );
        let AgentState::Reacting { t_left, .. } = agent.state else {
            panic!("the animal reacts");
        };
        let expected = FREEZE_S * (FREEZE_CALM_FACTOR - FREEZE_FEAR_FACTOR);
        assert!((t_left - expected).abs() <= TOLERANCE);
    }

    /// UT-160 An alarm node queues its alarm from where the animal stands, each after
    /// the one before, and any other node queues nothing.
    #[test]
    fn an_alarm_node_queues_its_alarm() {
        let mut species = freezer();
        let tail = ReactionNode {
            do_: Reaction::Alarm(AlarmKind::TailFlag),
            next: Vec::new(),
        };
        species
            .brain
            .threat
            .reactions
            .insert("tail".to_string(), tail);
        let mut agent = Agent::calm();
        agent.id = 3;
        agent.pos = Vec2::new(2.0, 1.0);
        let mut out = Outbox::default();
        start_reaction(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut out,
            "freeze",
        );
        assert!(out.effects.is_empty());
        start_reaction(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut out,
            "tail",
        );
        start_reaction(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut out,
            "tail",
        );
        let alarm = EffectKind::Alarm {
            kind: AlarmKind::TailFlag,
            pos: agent.pos,
            species: agent.species.clone(),
            threat: agent.pos,
            faction: None,
        };
        let queued: Vec<_> = out
            .effects
            .iter()
            .map(|e| (e.source, e.seq, e.kind.clone()))
            .collect();
        assert_eq!(queued, [(3, 0, alarm.clone()), (3, 1, alarm)]);
    }

    // ---- react --------------------------------------------------------------

    /// UT-086 A flight heads for the nearest shelter, and with none at hand runs
    /// straight away from the threat.
    #[test]
    fn a_flight_runs_to_shelter_or_away() {
        let species = freezer();
        let burrow = Vec2::new(0.0, 10.0);
        let world = Env {
            features: vec![Feature {
                kind: FeatureKind::Burrow,
                pos: burrow,
                radius: 0.0,
            }],
            ..Env::new(NOWHERE)
        };
        let mut agent = Agent::calm();
        agent.threat = Some(Vec2::new(5.0, 0.0));
        start_reaction(
            &mut agent,
            &species,
            &world,
            &ExtRegistry::default(),
            &mut Outbox::default(),
            "flee",
        );
        react(&mut agent, &species, &world, &ExtRegistry::default(), 0.1);
        assert_eq!(agent.goal, Some(burrow));

        start_reaction(
            &mut agent,
            &species,
            &NOWHERE,
            &ExtRegistry::default(),
            &mut Outbox::default(),
            "flee",
        );
        react(&mut agent, &species, &NOWHERE, &ExtRegistry::default(), 0.1);
        let away = Vec2::new(-FLEE_AWAY_M, 0.0);
        assert!(agent.goal.is_some_and(|g| (g - away).length() <= TOLERANCE));
    }

    /// UT-162 A member of a herd runs from the danger the way its leader does, side by
    /// side, even when it stands nearer the danger; a lone animal runs straight away.
    #[test]
    fn a_herd_flees_the_way_its_leader_does() {
        let mut species = freezer();
        species.group = GroupKind::Group { leader: true };
        if let Some(flee) = species.brain.threat.reactions.get_mut("flee") {
            flee.do_ = Reaction::Flee {
                to: FleeTarget::Away,
            };
        }
        let mut leader = Agent::calm();
        leader.pos = Vec2::new(5.0, 0.0);
        let world = Env {
            neighbours: vec![Neighbour::of(&leader)],
            ..Env::new(NOWHERE)
        };
        let start = Vec2::new(0.0, 3.0);
        let goal_of = |species: &Species| {
            let mut member = Agent::calm();
            member.id = 1;
            member.pos = start;
            member.threat = Some(Vec2::ZERO);
            start_reaction(
                &mut member,
                species,
                &world,
                &ExtRegistry::default(),
                &mut Outbox::default(),
                "flee",
            );
            react(&mut member, species, &world, &ExtRegistry::default(), 0.1);
            member.goal
        };
        let with_leader = start + Vec2::X * FLEE_AWAY_M;
        let herd = goal_of(&species);
        assert!(herd.is_some_and(|g| (g - with_leader).length() <= TOLERANCE));
        species.group = GroupKind::Solitary;
        let alone = start + Vec2::Y * FLEE_AWAY_M;
        assert!(goal_of(&species).is_some_and(|g| (g - alone).length() <= TOLERANCE));
    }

    // ---- custom reactions ---------------------------------------------------

    /// A game's reaction: a dash to a fixed spot that lasts `secs`.
    struct Dash {
        secs: f32,
        to: Vec2,
    }

    impl crate::ext::NoeticAction for Dash {
        fn secs(&self, _: &Agent, _: &dyn WorldView) -> f32 {
            self.secs
        }

        fn goal(&self, _: &Agent, _: &dyn WorldView) -> Option<Vec2> {
            Some(self.to)
        }
    }

    /// UT-197 A custom reaction lasts as long as the action registered for it says and
    /// goes where it says; one nobody registered waits the default time in place.
    #[test]
    fn a_custom_reaction_runs_the_registered_action() {
        let mut species = freezer();
        species.brain.threat.reactions.insert(
            "dash".to_string(),
            ReactionNode {
                do_: Reaction::Custom("dash".to_string()),
                next: Vec::new(),
            },
        );
        let to = Vec2::new(10.0, 0.0);
        let mut ext = ExtRegistry::default();
        assert!(ext.register_action("dash", Dash { secs: 3.0, to }).is_ok());
        for (registry, secs, goal) in [
            (&ext, 3.0, Some(to)),
            (&ExtRegistry::default(), CUSTOM_S, None),
        ] {
            let mut agent = Agent::calm();
            start_reaction(
                &mut agent,
                &species,
                &NOWHERE,
                registry,
                &mut Outbox::default(),
                "dash",
            );
            let AgentState::Reacting { t_left, .. } = agent.state else {
                panic!("the animal reacts");
            };
            assert!((t_left - secs).abs() < TOLERANCE);
            react(&mut agent, &species, &NOWHERE, registry, 0.1);
            assert_eq!(agent.goal, goal);
        }
    }
}
