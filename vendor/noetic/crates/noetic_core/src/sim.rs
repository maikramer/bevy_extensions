//! One step of the simulation for each animal: it thinks (its needs rise and, while it
//! is choosing, it picks an activity), it acts (it runs the step it is in), and what it
//! did to the others, such as an alarm, reaches them.
use glam::Vec2;

use crate::agent::memory::update_memory;
use crate::agent::needs::update_needs;
use crate::agent::{Agent, AgentState};
use crate::conflict::{answer_challenge, apply_damage, heal};
use crate::emotion::update_fear;
use crate::ext::ExtRegistry;
use crate::factions::update_factions;
use crate::learning::learn;
use crate::learning::teaching::be_taught;
use crate::locomotion::{Movement, locomotion, move_body};
use crate::model::{AlarmKind, MarkKind, Meaning, Need, Species};
use crate::perception::perceive;
use crate::reaction::{react, threat_branch};
use crate::relations::{SocialAct, note_act, think_social};
use crate::social::{follow_group, propagate_alarm};
use crate::steps::{do_activity, enter_step};
use crate::territory::decay_marks;
use crate::utility::choose_activity;
use crate::world::{Neighbour, ScentMark, SimWorld, WorldView, game_hours, set_hour};

// ==== Config =================================================================

/// How near a member of a faction must be to one of its own being hurt to come and
/// defend it, in metres (FR-905).
const DEFEND_M: f32 = 15.0;
/// How much hunger a meal shared by a friend takes away (FR-905).
const FED_HUNGER: f32 = 30.0;

// ==== Effects ================================================================

/// TYP-23 What one animal does to the others: the source's id, its place in the outbox
/// it was queued in, and what it is. Effects are applied in (source, seq) order
/// (PF-04), so the order the animals ran in never changes the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub source: u32,
    pub seq: u16,
    pub kind: EffectKind,
}

/// What an effect is: an alarm of `kind` raised at `pos` by an animal of `species`,
/// warning of the danger at `threat`; `dmg` points of damage to animal `target`; a
/// challenge to it from an animal at `from`; or a scent mark left at `pos`, lasting
/// `lasts_h` game hours.
#[derive(Debug, Clone, PartialEq)]
pub enum EffectKind {
    Alarm {
        kind: AlarmKind,
        pos: Vec2,
        species: String,
        threat: Vec2,
        /// The faction of the one that raised it, for a shout (FR-905).
        faction: Option<u32>,
    },
    /// A round of a fight: who takes it, from where, and the faction of the one hurt,
    /// whose members near it come to defend it (FR-905).
    Damage {
        target: u32,
        dmg: f32,
        from: Vec2,
        faction: Option<u32>,
    },
    Challenge {
        target: u32,
        from: Vec2,
    },
    /// One human's act toward another (FR-902).
    Social {
        target: u32,
        act: SocialAct,
    },
    Mark {
        species: String,
        faction: Option<u32>,
        kind: MarkKind,
        meaning: Meaning,
        pos: Vec2,
        lasts_h: f32,
    },
}

impl EffectKind {
    /// The scent mark this effect leaves in the world, if it is a mark.
    pub fn scent_mark(&self) -> Option<ScentMark> {
        let EffectKind::Mark {
            species,
            faction,
            kind,
            meaning,
            pos,
            lasts_h,
        } = self
        else {
            return None;
        };
        Some(ScentMark {
            species: species.clone(),
            faction: *faction,
            kind: *kind,
            meaning: *meaning,
            pos: *pos,
            age_h: 0.0,
            lasts_h: *lasts_h,
        })
    }
}

/// TYP-24 What an animal queues for the others while it thinks; the host gathers every
/// outbox after Act and applies what it holds. Events join with their code.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outbox {
    pub effects: Vec<Effect>,
}

impl Outbox {
    /// Queues `kind` from the animal with id `source`, after what is already queued.
    pub fn push(&mut self, source: u32, kind: EffectKind) {
        // past 65 535 effects they share the last seq, and the stable sort keeps them
        // in the order they were queued
        let seq = u16::try_from(self.effects.len()).unwrap_or(u16::MAX);
        self.effects.push(Effect { source, seq, kind });
    }
}

// ==== Systems ================================================================

/// API-COR-001 One step of the world for `dt` real seconds: the clock moves on
/// (PRC-01), then every animal thinks and after that every animal acts and the simple
/// mover moves it, each in id order and seeing the others where the step began, as
/// the Think and Act sets of the game run them (NFR-02); an animal whose species is
/// missing stays idle (NFR-12), and a `dt` that is negative, NaN or infinite counts
/// as 0. Last, the scent marks age (API-COR-015) and what the animals queued reaches
/// the others in (source, seq) order, each effect visiting them in id order
/// (API-COR-022); a mark joins the world instead. The returned events join with their
/// code.
pub fn tick(world: &mut SimWorld, dt: f32) {
    // the game passes dt in, and one bad value would leave the clock and every need
    // NaN for good, or run time backwards
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let clock = &mut world.env.clock;
    let hours = game_hours(clock, dt);
    set_hour(clock, clock.hour + hours);
    // ponytail: every animal thinks on every step, where the game thinks at think_hz
    // with think_due; the editor joins it if thousands of animals make ticks slow
    // all think before any acts: once perception reads what act moves, an animal
    // must see the others where the step began, as in the game
    let SimWorld {
        env,
        agents,
        species: table,
    } = world;
    env.neighbours = agents
        .iter()
        .filter(|agent| agent.state != AgentState::Dead)
        .map(|agent| Neighbour::of_in(agent, table.get(&agent.species)))
        .collect();
    let mut out = Outbox::default();
    // the editor has no game code, so custom reactions only wait their time (IF-06)
    let ext = ExtRegistry::default();
    for agent in agents.iter_mut() {
        let Some(species) = table.get(&agent.species) else {
            continue;
        };
        think_agent(agent, species, env, &ext, dt, &mut out);
    }
    for agent in agents.iter_mut() {
        let Some(species) = table.get(&agent.species) else {
            continue;
        };
        let movement = act_agent(agent, species, env, &ext, dt, false, &mut out);
        // the editor has no game to move its bodies, so the simple mover does it
        move_body(agent, &movement, dt);
    }
    // ponytail: every effect visits every animal; the spatial grid (PF-02) joins when
    // herds of hundreds make it slow
    decay_marks(&mut env.marks, hours);
    for effect in &route_effects(out.effects, &mut env.marks) {
        for agent in agents.iter_mut() {
            if let Some(species) = table.get(&agent.species) {
                apply_effect(effect, agent, species);
            }
        }
    }
    update_factions(&mut env.factions, agents, table, hours);
}

/// API-COR-023 Whether the animal with order `id` thinks on fixed step `step` when every
/// animal thinks once every `stride` steps: the animals spread evenly over the steps,
/// so the work of one think is shared out. A stride of 0 counts as 1.
pub fn think_due(id: u32, step: u64, stride: u32) -> bool {
    (step + u64::from(id)).is_multiple_of(u64::from(stride.max(1)))
}

/// API-COR-020 One animal thinks for `dt` real seconds: a dead one does nothing; it
/// heals, waits out a fight it put off, and its needs rise by the game hours they make
/// (PRC-02), it looks around and its fear follows what it saw, past the
/// threshold it walks its reaction graph, queueing in `out` the alarms it raises and
/// running the custom reactions the game registered in `ext`, and while it is
/// choosing it picks an activity and enters its first step.
pub fn think_agent(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
    dt: f32,
    out: &mut Outbox,
) {
    if agent.state == AgentState::Dead {
        return;
    }
    let delta_hours = game_hours(view, dt);
    agent.age_h += delta_hours;
    heal(agent, species, delta_hours);
    learn(agent, species, delta_hours);
    be_taught(agent, species, view, delta_hours);
    think_social(agent, species, view, dt, delta_hours, out);
    agent.fight_cooldown_s = (agent.fight_cooldown_s - dt).max(0.0);
    update_needs(agent, species, view, delta_hours);
    let percepts = perceive(agent, species, view, ext);
    if let Some(strongest) = percepts.strongest() {
        agent.threat = Some(strongest.stimulus.pos);
    }
    update_memory(agent, species, &percepts, dt, delta_hours);
    update_fear(agent, &percepts, view, dt);
    threat_branch(agent, species, view, ext, out);
    if agent.state == AgentState::Choosing
        && let Some((name, _scores)) = choose_activity(agent, species, view, ext)
        && let Some(activity) = species.activities.get(&name)
    {
        enter_step(agent, &name, activity, 0);
    }
}

/// API-COR-021 One animal acts for `dt` real seconds; a dead one stays still. When the
/// game said its goal cannot be reached (`move_failed`) the move gives up first, a
/// step failing back to choosing and a flight ending; then a reacting animal counts its
/// reaction down and any other runs the step of its activity (PRC-11) and keeps near
/// its herd (PRC-12), and it says how it wants its body to move (PRC-15). A round of a
/// fight (PRC-13) and the marks of a Mark step (PRC-14) go to `out` with their step;
/// a custom reaction moves as its action in `ext` says.
pub fn act_agent(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
    dt: f32,
    move_failed: bool,
    out: &mut Outbox,
) -> Movement {
    if agent.state == AgentState::Dead {
        return Movement::default();
    }
    if move_failed && agent.goal.take().is_some() {
        match &mut agent.state {
            AgentState::InActivity { .. } => agent.state = AgentState::Choosing,
            AgentState::Reacting { t_left, .. } => *t_left = 0.0,
            AgentState::Choosing | AgentState::Dead => {}
        }
    }
    if matches!(agent.state, AgentState::Reacting { .. }) {
        react(agent, species, view, ext, dt);
    } else {
        do_activity(agent, species, view, dt, out);
        follow_group(agent, species, view);
    }
    locomotion(agent, species)
}

/// API-COR-022 Puts `effects` in (source, seq) order, so the order the animals ran in
/// never changes the result (PF-04), and lays each scent mark among them in `marks`;
/// it returns the rest, which the host then applies to each of its animals in id
/// order. The editor's `tick` and the game's Apply set share it, so they cannot drift.
pub fn route_effects(mut effects: Vec<Effect>, marks: &mut Vec<ScentMark>) -> Vec<Effect> {
    effects.sort_by_key(|effect| (effect.source, effect.seq));
    effects.retain(|effect| match effect.kind.scent_mark() {
        Some(mark) => {
            marks.push(mark);
            false
        }
        None => true,
    });
    effects
}

/// API-COR-022 Applies one queued effect to one animal of `species` (PRC-17): an alarm
/// frightens it by how far it was raised and whether by its own species (API-COR-008);
/// damage and a challenge reach only their target (API-COR-014, API-COR-013); a mark
/// reaches no animal, the host keeps it in the world. An animal never feels its own
/// effects, and a dead one feels nothing.
pub fn apply_effect(effect: &Effect, receiver: &mut Agent, species: &Species) {
    if receiver.id == effect.source || receiver.state == AgentState::Dead {
        return;
    }
    match &effect.kind {
        EffectKind::Alarm {
            kind,
            pos,
            species,
            threat,
            faction,
        } => {
            let dist = receiver.pos.distance(*pos);
            // a shout is heeded by its faction alone, any other alarm by the species
            let same_species = if *kind == AlarmKind::Shout {
                faction.is_some() && *faction == receiver.social.faction
            } else {
                *species == receiver.species
            };
            propagate_alarm(receiver, *kind, *threat, dist, same_species);
        }
        EffectKind::Damage {
            target,
            from,
            faction: Some(faction),
            ..
        } if *target != receiver.id
            && receiver.social.faction == Some(*faction)
            && receiver.pos.distance(*from) <= DEFEND_M
            && species.social.is_some() =>
        {
            note_act(receiver, effect.source, SocialAct::Attacked);
            if receiver.rival.is_none() {
                answer_challenge(receiver, species, effect.source, *from);
            }
        }
        EffectKind::Damage { target, dmg, .. } if *target == receiver.id => {
            apply_damage(receiver, species, *dmg);
            if species.social.is_some() {
                note_act(receiver, effect.source, SocialAct::Attacked);
            }
        }
        EffectKind::Social { target, act } if *target == receiver.id => {
            if species.social.is_some() {
                note_act(receiver, effect.source, *act);
            }
            if *act == SocialAct::Fed {
                receiver.needs[Need::Hunger] = (receiver.needs[Need::Hunger] - FED_HUNGER).max(0.0);
            }
        }
        EffectKind::Challenge { target, from } if *target == receiver.id => {
            answer_challenge(receiver, species, effect.source, *from);
        }
        EffectKind::Damage { .. }
        | EffectKind::Challenge { .. }
        | EffectKind::Social { .. }
        | EffectKind::Mark { .. } => {}
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::agent::needs::NEED_MAX;
    use crate::model::{
        Activity, Curve, GroupKind, Need, Reaction, ReactionNode, Step, StepKind, ThreatBranch,
        Trait,
    };
    use crate::world::{Clock, Env, HOURS_PER_DAY};

    const TOLERANCE: f32 = 1e-4;
    const RATE_PER_H: f32 = 10.0;
    const SECS_PER_GAME_HOUR: f32 = 60.0;
    /// Half an hour before midnight, so one game hour ends half an hour after it.
    const LATE_H: f32 = 23.5;
    const NOON_H: f32 = 12.0;

    /// A world at `hour` with one calm animal of the `test` species.
    fn world(hour: f32, secs_per_game_hour: f32) -> SimWorld {
        SimWorld {
            env: Env::new(Clock {
                hour,
                secs_per_game_hour,
            }),
            agents: vec![Agent::calm()],
            species: BTreeMap::from([("test".to_string(), Species::diurnal(RATE_PER_H))]),
        }
    }

    // ---- tick ---------------------------------------------------------------

    /// UT-066 A game hour that passes midnight brings the clock back to the start of
    /// the day.
    #[test]
    fn the_clock_wraps_past_midnight() {
        let mut world = world(LATE_H, SECS_PER_GAME_HOUR);
        tick(&mut world, SECS_PER_GAME_HOUR);
        let expected = LATE_H + 1.0 - HOURS_PER_DAY;
        assert!((world.env.clock.hour - expected).abs() < TOLERANCE);
    }

    /// UT-067 An animal whose species is missing stays as it was, and the others still
    /// live on.
    #[test]
    fn an_animal_of_a_missing_species_stays_as_it_was() {
        let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
        let mut lost = Agent::calm();
        lost.species = "missing".to_string();
        world.agents.push(lost.clone());
        tick(&mut world, SECS_PER_GAME_HOUR);
        assert_eq!(world.agents.get(1), Some(&lost));
        assert!(
            world
                .agents
                .first()
                .is_some_and(|agent| agent.needs[Need::Thirst] > 0.0)
        );
    }

    /// UT-068 A game hour of no length stops game time: the clock stays and the needs
    /// do not rise.
    #[test]
    fn a_game_hour_of_no_length_stops_game_time() {
        let mut world = world(NOON_H, 0.0);
        tick(&mut world, SECS_PER_GAME_HOUR);
        assert!((world.env.clock.hour - NOON_H).abs() < TOLERANCE);
        assert_eq!(world.agents.first(), Some(&Agent::calm()));
    }

    /// UT-071 A step that is negative, NaN or infinite changes nothing but the view's
    /// copy of where the animals stand.
    #[test]
    fn a_bad_step_changes_nothing() {
        for dt in [-SECS_PER_GAME_HOUR, f32::NAN, f32::INFINITY] {
            let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
            let mut before = world.clone();
            tick(&mut world, dt);
            // every step copies the animals into the view first, whatever its dt
            before.env.neighbours = before.agents.iter().map(Neighbour::of).collect();
            assert_eq!(world, before, "dt {dt}");
        }
    }

    /// UT-157 In a tick the herd sees itself where the step began: a member far from
    /// its leader walks toward it, and the leader stays.
    #[test]
    fn a_member_walks_back_to_its_leader_in_a_tick() {
        let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
        for species in world.species.values_mut() {
            species.group = GroupKind::Group { leader: true };
        }
        let start = Vec2::X * 20.0;
        let mut far = Agent::calm();
        far.id = 1;
        far.pos = start;
        world.agents.push(far);
        tick(&mut world, 0.1);
        assert_eq!(world.env.neighbours.len(), 2);
        assert_eq!(world.agents.first().map(|a| a.pos), Some(Vec2::ZERO));
        let walked = world.agents.get(1).map(|a| a.pos.length());
        assert!(walked.is_some_and(|d| d < start.length()));
    }

    /// UT-161 A raised tail reaches the herd within the step, never the animal that
    /// raised it, and the member it frightened reacts on the next step.
    #[test]
    fn a_raised_tail_frightens_the_herd() {
        let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
        let tail = ReactionNode {
            do_: Reaction::Alarm(AlarmKind::TailFlag),
            next: Vec::new(),
        };
        for species in world.species.values_mut() {
            species.brain.threat = ThreatBranch {
                first: vec![("tail".to_string(), 100)],
                reactions: BTreeMap::from([("tail".to_string(), tail.clone())]),
            };
        }
        let fear_threshold = Species::diurnal(RATE_PER_H).needs.fear_threshold;
        if let Some(first) = world.agents.first_mut() {
            first.fear = NEED_MAX;
        }
        let mut member = Agent::calm();
        member.id = 1;
        member.pos = Vec2::X * 10.0;
        member.traits[Trait::Fear] = 100;
        world.agents.push(member);
        tick(&mut world, 0.1);
        let raiser = world.agents.first();
        assert!(raiser.is_some_and(|a| a.fear < NEED_MAX && a.threat.is_none()));
        let member = world.agents.get(1);
        assert!(member.is_some_and(|a| a.fear > fear_threshold && a.threat == Some(Vec2::ZERO)));
        tick(&mut world, 0.1);
        let reacting = world.agents.get(1).map(|a| a.state.clone());
        assert!(matches!(reacting, Some(AgentState::Reacting { node, .. }) if node == "tail"));
    }

    /// UT-172 A round of a fight that ends in a tick hurts the rival within the step
    /// and challenges it, and a timid rival takes fright from the fighter.
    #[test]
    fn a_round_of_a_fight_hurts_the_rival_in_a_tick() {
        let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
        let round_s = 0.05;
        let fight = Activity {
            need: Need::Fight,
            curve: Curve::Accelerating,
            weight: 1.0,
            steps: vec![Step {
                do_: StepKind::Fight,
                secs: (round_s, round_s),
                anim: None,
                ability: None,
            }],
        };
        for species in world.species.values_mut() {
            species
                .activities
                .insert("fight".to_string(), fight.clone());
        }
        if let Some(fighter) = world.agents.first_mut() {
            fighter.state = AgentState::InActivity {
                act: "fight".to_string(),
                step: 0,
                t_left: round_s,
            };
        }
        let mut rival = Agent::calm();
        rival.id = 1;
        rival.pos = Vec2::X * 2.0;
        let full = rival.health;
        world.agents.push(rival);
        tick(&mut world, round_s * 2.0);
        let rival = world.agents.get(1);
        assert!(rival.is_some_and(|a| a.health < full && a.threat == Some(Vec2::ZERO)));
    }

    /// UT-178 A `Mark` step that ends in a tick leaves its marks in the world, where
    /// they then age with the game hours.
    #[test]
    fn a_mark_step_leaves_its_marks_in_the_world() {
        let mut world = world(NOON_H, SECS_PER_GAME_HOUR);
        let mark_s = 0.05;
        let mark = Activity {
            need: Need::Mark,
            curve: Curve::Step,
            weight: 1.0,
            steps: vec![Step {
                do_: StepKind::Mark,
                secs: (mark_s, mark_s),
                anim: None,
                ability: None,
            }],
        };
        for species in world.species.values_mut() {
            species.activities.insert("mark".to_string(), mark.clone());
            species.scent_marks.enabled = true;
            species.scent_marks.kinds = vec![MarkKind::Urine];
            species.scent_marks.meaning = vec![Meaning::Safe];
        }
        if let Some(marker) = world.agents.first_mut() {
            marker.state = AgentState::InActivity {
                act: "mark".to_string(),
                step: 0,
                t_left: mark_s,
            };
        }
        tick(&mut world, mark_s * 2.0);
        let left: Vec<_> = world
            .env
            .marks
            .iter()
            .map(|m| (m.kind, m.meaning))
            .collect();
        assert_eq!(left, [(MarkKind::Urine, Meaning::Safe)]);
        tick(&mut world, SECS_PER_GAME_HOUR);
        assert!(world.env.marks.first().is_some_and(|m| m.age_h > 0.0));
    }

    // ---- act_agent ----------------------------------------------------------

    /// UT-098 A goal the game cannot reach fails the step, and the animal chooses
    /// again.
    #[test]
    fn an_unreachable_goal_fails_the_step() {
        let clock = Clock {
            hour: NOON_H,
            secs_per_game_hour: SECS_PER_GAME_HOUR,
        };
        let mut agent = Agent::calm();
        agent.goal = Some(Vec2::X);
        agent.state = AgentState::InActivity {
            act: "graze".to_string(),
            step: 0,
            t_left: 1.0,
        };
        let out = &mut Outbox::default();
        act_agent(
            &mut agent,
            &Species::diurnal(RATE_PER_H),
            &clock,
            &ExtRegistry::default(),
            0.1,
            true,
            out,
        );
        assert_eq!(agent.state, AgentState::Choosing);
        assert_eq!(agent.goal, None);
    }

    // ---- apply_effect -------------------------------------------------------

    /// UT-240 A shout frightens only the members of the shouter's faction, and a meal
    /// shared by a friend feeds a human and builds its trust (FR-905).
    #[test]
    fn a_faction_shares_its_shouts_and_its_food() {
        let human = Species {
            social: Some(crate::model::SocialSpec::default()),
            ..Species::default()
        };
        let shout = Effect {
            source: 9,
            seq: 0,
            kind: EffectKind::Alarm {
                kind: AlarmKind::Shout,
                pos: Vec2::ZERO,
                species: "test".into(),
                threat: Vec2::X,
                faction: Some(1),
            },
        };
        let mut member = Agent::calm();
        member.social.faction = Some(1);
        let mut outsider = Agent::calm();
        outsider.social.faction = Some(2);
        apply_effect(&shout, &mut member, &human);
        apply_effect(&shout, &mut outsider, &human);
        assert!(member.fear > 0.0);
        assert!(outsider.fear.abs() <= TOLERANCE);
        let meal = Effect {
            source: 9,
            seq: 1,
            kind: EffectKind::Social {
                target: member.id,
                act: SocialAct::Fed,
            },
        };
        member.needs[Need::Hunger] = 80.0;
        apply_effect(&meal, &mut member, &human);
        assert!(member.needs[Need::Hunger] < 80.0);
        assert!(member.social.known.get(&9).is_some_and(|r| r.trust > 0.0));
    }

    // ---- think_due ----------------------------------------------------------

    /// UT-036 With a stride of 6, each of twelve animals is due exactly once in six
    /// steps.
    #[test]
    fn every_animal_thinks_once_per_stride() {
        const STRIDE: u32 = 6;
        for id in 0..12 {
            let due = (0..u64::from(STRIDE))
                .filter(|&step| think_due(id, step, STRIDE))
                .count();
            assert_eq!(due, 1, "animal {id}");
        }
        assert!(think_due(5, 3, 0));
    }

    // ---- think_agent --------------------------------------------------------

    /// UT-038 The same animal, world and step think the same twice, the choice and
    /// its noise included.
    #[test]
    fn the_same_animal_thinks_the_same_twice() {
        let mut species = Species::diurnal(RATE_PER_H);
        species.brain.choose.noise = 0.3;
        species.brain.choose.options = vec!["graze".to_string()];
        let graze = Activity {
            need: Need::Hunger,
            curve: Curve::Linear,
            weight: 1.0,
            steps: vec![Step {
                do_: StepKind::Eat,
                secs: (1.0, 2.0),
                anim: None,
                ability: None,
            }],
        };
        species.activities.insert("graze".to_string(), graze);
        let clock = Clock {
            hour: NOON_H,
            secs_per_game_hour: SECS_PER_GAME_HOUR,
        };
        let mut first = Agent::calm();
        let mut second = first.clone();
        think_agent(
            &mut first,
            &species,
            &clock,
            &ExtRegistry::default(),
            SECS_PER_GAME_HOUR,
            &mut Outbox::default(),
        );
        think_agent(
            &mut second,
            &species,
            &clock,
            &ExtRegistry::default(),
            SECS_PER_GAME_HOUR,
            &mut Outbox::default(),
        );
        assert_eq!(first, second);
        // it did choose, so the noise and the drawn step time were part of the run
        assert!(matches!(first.state, AgentState::InActivity { .. }));
    }
}
