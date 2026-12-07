//! How an animal does an activity, one step at a time: each step lasts a drawn time and
//! may lower a need while it runs (API-COR-011).
use std::f32::consts::TAU;

use glam::Vec2;

use crate::agent::needs::NEED_MIN;
use crate::agent::{Agent, AgentState};
use crate::conflict::{FIGHT_COOLDOWN_S, RIVAL_SEARCH_M, fight, rival_near};
use crate::learning::{note_activity, note_done};
use crate::model::{Activity, GoToTarget, Need, Shelter, Species, Step, StepKind};
use crate::reaction::shelter_kind;
use crate::relations::{SocialAct, friend_near, note_act};
use crate::sim::{EffectKind, Outbox};
use crate::territory::leave_mark;
use crate::world::{FeatureKind, WorldView};

// ==== Config =================================================================

// how fast each step lowers its need per second while it runs, from the prototype
/// Hunger an `Eat` step takes off per second.
const EAT_HUNGER_DROP_PER_S: f32 = 14.0;
/// Thirst a `Drink` step takes off per second.
const DRINK_THIRST_DROP_PER_S: f32 = 20.0;
/// Fatigue a `Rest` step takes off per second.
const REST_FATIGUE_DROP_PER_S: f32 = 9.0;
/// Heat a `Wallow` step takes off per second.
const WALLOW_HEAT_DROP_PER_S: f32 = 14.0;
/// Urge to sing a `Sing` step takes off per second.
const SING_URGE_DROP_PER_S: f32 = 20.0;
/// How fast the human steps lower their needs, per second of the step (FR-901):
/// gathering and trading quickly, building slowly; talking lowers belonging and
/// distress.
const GATHER_DROP_PER_S: f32 = 10.0;
const BUILD_DROP_PER_S: f32 = 4.0;
const TRADE_DROP_PER_S: f32 = 15.0;
const TALK_COMPANY_DROP_PER_S: f32 = 12.0;
const TALK_DISTRESS_DROP_PER_S: f32 = 6.0;
/// How near a friend must be to talk or trade with, in metres: within call, since it
/// may have moved on while the human walked to where it was.
const TALK_REACH_M: f32 = 8.0;

/// How far a `GoTo` looks for a place of its kind, in metres: the whole editor world
/// (240 × 150 m) from anywhere in it.
const GOTO_SEARCH_M: f32 = 300.0;
/// How close to its goal the body counts as there, in metres.
const ARRIVE_M: f32 = 0.5;
/// Shortest stroll of a `Wander` step, in metres.
const WANDER_MIN_M: f32 = 3.0;
/// Longest stroll of a `Wander` step, in metres (from the prototype).
const WANDER_MAX_M: f32 = 10.0;

// ==== Steps ==================================================================

/// What one run of a step tells the caller: keep at it, move to the next step, or
/// drop the activity and choose again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Running,
    Done,
    Failed,
}

// ==== Systems ================================================================

/// Puts the animal in step `index` of activity `act` with its time drawn from the
/// step's `secs` and no goal yet (the start of API-COR-011); past the last step the
/// activity is over and the animal goes back to choosing.
pub(crate) fn enter_step(agent: &mut Agent, act: &str, activity: &Activity, index: usize) {
    agent.goal = None;
    // a step that needs an ability the animal lacks is skipped (FR-804)
    let lacks = |step: &Step| {
        step.ability
            .as_ref()
            .is_some_and(|ability| !agent.learning.unlocked.contains_key(ability))
    };
    let index = (index..activity.steps.len())
        .find(|&i| activity.steps.get(i).is_some_and(|step| !lacks(step)))
        .unwrap_or(activity.steps.len());
    match activity.steps.get(index) {
        Some(step) => {
            if index == 0 {
                note_activity(agent, act);
            }
            let t_left = agent.rng.range(step.secs.0, step.secs.1);
            agent.state = AgentState::InActivity {
                act: act.to_string(),
                step: index,
                t_left,
            };
        }
        None => {
            if index > 0 {
                let fight = activity.steps.iter().any(|s| s.do_ == StepKind::Fight);
                note_done(agent, fight);
            }
            agent.state = AgentState::Choosing;
        }
    }
}

/// API-COR-011 Runs one step of the activity the animal is in for `dt` seconds. A move
/// step (`GoTo`, `Wander`) first sets the goal of the body, and a `GoTo` fails when the
/// world has no place of its kind, or no rival of its species near (ALG-11); an act
/// step lowers its need for the part of `dt` the step still had, never below its
/// lowest value, a `Fight` step lands one round in `out` as its time runs out
/// (API-COR-013), failing when the rival got away, and a `Mark` step leaves its marks
/// in `out` then (API-COR-015). The step is done once its time is
/// over or, for a move step, its goal reached. A step run outside an activity fails,
/// and nothing changes on a failure.
pub fn run_step(
    agent: &mut Agent,
    species: &Species,
    step: &Step,
    view: &dyn WorldView,
    dt: f32,
    out: &mut Outbox,
) -> StepStatus {
    if !matches!(agent.state, AgentState::InActivity { .. }) {
        return StepStatus::Failed;
    }
    if agent.goal.is_none() {
        match step.do_ {
            StepKind::GoTo(GoToTarget::Rival) => {
                // a human goes for the one it chose (FR-911); an animal for the nearest
                let chosen = species.social.as_ref().and(agent.rival).and_then(|id| {
                    view.neighbours(agent.pos, RIVAL_SEARCH_M)
                        .into_iter()
                        .find(|n| n.id == id)
                });
                let Some(rival) = chosen.or_else(|| rival_near(agent, view, RIVAL_SEARCH_M)) else {
                    return StepStatus::Failed;
                };
                agent.goal = Some(rival.pos);
                agent.rival = Some(rival.id);
            }
            StepKind::GoTo(GoToTarget::Friend) => {
                let Some(friend) = friend_near(agent, view, RIVAL_SEARCH_M) else {
                    return StepStatus::Failed;
                };
                agent.goal = Some(friend.pos);
            }
            StepKind::GoTo(target) => {
                let place = feature_for(target, species.shelter)
                    .and_then(|kind| view.nearest(kind, agent.pos, GOTO_SEARCH_M));
                // with no shelter about, an animal marks where it stands instead of
                // failing and choosing to mark again on every tick
                let place = match (place, target) {
                    (Some(place), _) => place,
                    (None, GoToTarget::MarkSpot) => agent.pos,
                    (None, _) => return StepStatus::Failed,
                };
                agent.goal = Some(place);
            }
            StepKind::Wander => {
                let angle = agent.rng.range(0.0, TAU);
                let distance = agent.rng.range(WANDER_MIN_M, WANDER_MAX_M);
                agent.goal = Some(agent.pos + Vec2::from_angle(angle) * distance);
            }
            _ => {}
        }
    }
    let AgentState::InActivity { t_left, .. } = &mut agent.state else {
        return StepStatus::Failed;
    };
    // only the time the step still had relieves, so the result does not depend on dt
    let ran_s = dt.min(*t_left).max(0.0);
    if let Some((need, per_s)) = relief(step.do_) {
        agent.needs[need] = (agent.needs[need] - per_s * ran_s).max(NEED_MIN);
    }
    *t_left -= dt;
    let time_over = *t_left <= 0.0;
    if step.do_ == StepKind::Fight && time_over && !fight(agent, species, view, out) {
        return StepStatus::Failed;
    }
    if step.do_ == StepKind::Mark && time_over {
        leave_mark(agent, species, out);
    }
    if step.do_ == StepKind::Talk {
        agent.needs[Need::Distress] =
            (agent.needs[Need::Distress] - TALK_DISTRESS_DROP_PER_S * ran_s).max(NEED_MIN);
    }
    if matches!(step.do_, StepKind::Talk | StepKind::Trade | StepKind::Share) && time_over {
        let act = match step.do_ {
            StepKind::Talk => SocialAct::Talked,
            StepKind::Share => SocialAct::Fed,
            _ => SocialAct::Traded,
        };
        let Some(friend) = friend_near(agent, view, TALK_REACH_M).map(|n| n.id) else {
            return StepStatus::Failed;
        };
        note_act(agent, friend, act);
        out.push(
            agent.id,
            EffectKind::Social {
                target: friend,
                act,
            },
        );
    }
    // only a move step ends on arrival: a goal a herd gave an act step must not cut
    // it short, nor end a fight or a mark before its round or its marks
    let moving = matches!(step.do_, StepKind::GoTo(_) | StepKind::Wander);
    let arrived = moving
        && agent
            .goal
            .is_some_and(|goal| goal.distance(agent.pos) <= ARRIVE_M);
    if time_over || arrived {
        StepStatus::Done
    } else {
        StepStatus::Running
    }
}

/// What an animal in an activity does for `dt` seconds (PRC-11 of API-COR-021): runs
/// its current step, moves to the next one when it is done, and goes back to choosing
/// when the step fails or the activity is gone from the species. A rival that got
/// away puts off the next fight by `FIGHT_COOLDOWN_S` (ALG-11).
pub(crate) fn do_activity(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    dt: f32,
    out: &mut Outbox,
) {
    let AgentState::InActivity { act, step, .. } = &agent.state else {
        return;
    };
    // own copies: run_step needs the whole agent, so nothing may still point into it
    let (act, index) = (act.clone(), *step);
    let Some(activity) = species.activities.get(&act) else {
        agent.state = AgentState::Choosing;
        return;
    };
    let Some(step) = activity.steps.get(index) else {
        agent.state = AgentState::Choosing;
        return;
    };
    match run_step(agent, species, step, view, dt, out) {
        StepStatus::Running => {}
        StepStatus::Done => enter_step(agent, &act, activity, index + 1),
        StepStatus::Failed => {
            if matches!(
                step.do_,
                StepKind::GoTo(GoToTarget::Rival) | StepKind::Fight
            ) {
                agent.fight_cooldown_s = FIGHT_COOLDOWN_S;
            }
            agent.goal = None;
            agent.state = AgentState::Choosing;
        }
    }
}

/// Whether the animal is resting now: in an activity whose current step is `Rest`
/// (ALG-02 keeps fatigue from rising then).
pub(crate) fn is_resting(agent: &Agent, species: &Species) -> bool {
    current_step(agent, species).is_some_and(|step| step.do_ == StepKind::Rest)
}

/// The step of its activity the animal is at now; `None` when it is not in one, or
/// the activity or step is gone from the species.
pub(crate) fn current_step<'a>(agent: &Agent, species: &'a Species) -> Option<&'a Step> {
    let AgentState::InActivity { act, step, .. } = &agent.state else {
        return None;
    };
    species.activities.get(act)?.steps.get(*step)
}

// ==== Helpers ================================================================

/// The kind of place a `GoTo` looks for: the shelter of the species for `Shelter` and
/// for a mark spot; `None` for a rival, which is an animal, not a place.
pub(crate) fn feature_for(target: GoToTarget, shelter: Shelter) -> Option<FeatureKind> {
    match target {
        GoToTarget::Food => Some(FeatureKind::Food),
        GoToTarget::Water => Some(FeatureKind::Water),
        GoToTarget::Mud => Some(FeatureKind::Mud),
        GoToTarget::Perch => Some(FeatureKind::Tree),
        // an animal marks around its shelter, the place it keeps safe (FR-506)
        GoToTarget::Shelter | GoToTarget::MarkSpot => Some(shelter_kind(shelter)),
        GoToTarget::Rival | GoToTarget::Friend => None,
    }
}

/// The need a step lowers while it runs and by how much per second; `None` for a step
/// that lowers none.
pub(crate) fn relief(kind: StepKind) -> Option<(Need, f32)> {
    match kind {
        StepKind::Eat => Some((Need::Hunger, EAT_HUNGER_DROP_PER_S)),
        StepKind::Drink => Some((Need::Thirst, DRINK_THIRST_DROP_PER_S)),
        StepKind::Rest => Some((Need::Fatigue, REST_FATIGUE_DROP_PER_S)),
        StepKind::Wallow => Some((Need::Heat, WALLOW_HEAT_DROP_PER_S)),
        StepKind::Sing => Some((Need::Sing, SING_URGE_DROP_PER_S)),
        StepKind::Gather => Some((Need::Resources, GATHER_DROP_PER_S)),
        StepKind::Build => Some((Need::Resources, BUILD_DROP_PER_S)),
        StepKind::Trade => Some((Need::Resources, TRADE_DROP_PER_S)),
        StepKind::Talk => Some((Need::Company, TALK_COMPANY_DROP_PER_S)),
        StepKind::Wander
        | StepKind::GoTo(_)
        | StepKind::Sniff
        | StepKind::Watch
        | StepKind::Groom
        | StepKind::Dig
        | StepKind::Mark
        | StepKind::Rub
        | StepKind::Fight
        | StepKind::Perch
        | StepKind::Guard
        | StepKind::Share
        | StepKind::Teach => None,
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Curve;
    use crate::world::{Clock, Env, Feature, Neighbour};

    /// A world with nothing in it, at noon; these tests only need its clock.
    const NOWHERE: Clock = Clock {
        hour: 12.0,
        secs_per_game_hour: 60.0,
    };

    const TOLERANCE: f32 = 1e-4;
    /// How long the test step lasts.
    const STEP_S: f32 = 3.0;
    const HUNGER: f32 = 50.0;
    /// How long the first step of the test activity lasts.
    const EAT_SECS: (f32, f32) = (1.0, 2.0);
    /// A time longer than any step of the test activity, so each run finishes one.
    const LONG_S: f32 = 10.0;

    /// A hungry animal in the first step of an activity, with `STEP_S` to go.
    fn eating() -> Agent {
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = HUNGER;
        agent.state = AgentState::InActivity {
            act: "graze".to_string(),
            step: 0,
            t_left: STEP_S,
        };
        agent
    }

    /// A step of `kind` that lasts exactly `STEP_S`, with no animation.
    fn step(kind: StepKind) -> Step {
        Step {
            do_: kind,
            secs: (STEP_S, STEP_S),
            anim: None,
            ability: None,
        }
    }

    /// Runs `step` for `dt` in a world with nothing in it.
    fn run(agent: &mut Agent, step: &Step, dt: f32) -> StepStatus {
        run_step(
            agent,
            &Species::diurnal(0.0),
            step,
            &NOWHERE,
            dt,
            &mut Outbox::default(),
        )
    }

    // ---- run_step -----------------------------------------------------------

    /// UT-059 While an eating step runs, hunger drops at its rate and the step goes on.
    #[test]
    fn eating_lowers_hunger_while_the_step_runs() {
        let mut agent = eating();
        let dt = 1.0;
        assert_eq!(
            run(&mut agent, &step(StepKind::Eat), dt),
            StepStatus::Running
        );
        let expected = HUNGER - EAT_HUNGER_DROP_PER_S * dt;
        assert!((agent.needs[Need::Hunger] - expected).abs() <= TOLERANCE);
    }

    /// UT-060 A step is done once its time is over.
    #[test]
    fn a_step_is_done_when_its_time_is_over() {
        let mut agent = eating();
        // two runs of 2/3 of the step each: the first leaves time, the second passes it
        let dt = STEP_S * 2.0 / 3.0;
        assert_eq!(
            run(&mut agent, &step(StepKind::Eat), dt),
            StepStatus::Running
        );
        assert_eq!(run(&mut agent, &step(StepKind::Eat), dt), StepStatus::Done);
    }

    /// UT-061 A step that cannot happen fails and changes nothing: a `GoTo` in a world
    /// with no place of its kind, or any step while the animal is not in an activity.
    #[test]
    fn a_failed_step_changes_nothing() {
        let mut agent = eating();
        let before = agent.clone();
        let go_eat = step(StepKind::GoTo(GoToTarget::Food));
        assert_eq!(run(&mut agent, &go_eat, 1.0), StepStatus::Failed);
        assert_eq!(agent, before);

        let mut choosing = Agent::calm();
        choosing.needs[Need::Hunger] = HUNGER;
        let before = choosing.clone();
        assert_eq!(
            run(&mut choosing, &step(StepKind::Eat), 1.0),
            StepStatus::Failed
        );
        assert_eq!(choosing, before);
    }

    /// UT-072 A step that ends within `dt` relieves only for the time it still had.
    #[test]
    fn a_step_relieves_only_for_the_time_it_had_left() {
        let mut agent = eating();
        // the step has STEP_S left and runs for twice that
        run(&mut agent, &step(StepKind::Eat), STEP_S * 2.0);
        let expected = HUNGER - EAT_HUNGER_DROP_PER_S * STEP_S;
        assert!((agent.needs[Need::Hunger] - expected).abs() <= TOLERANCE);
    }

    /// UT-069 A step lowers its need down to the lowest value and never past it.
    #[test]
    fn a_step_never_lowers_a_need_below_its_lowest() {
        let mut agent = eating();
        // the whole step would take off twice the hunger the animal has
        agent.needs[Need::Hunger] = EAT_HUNGER_DROP_PER_S * STEP_S / 2.0;
        run(&mut agent, &step(StepKind::Eat), STEP_S);
        assert!((agent.needs[Need::Hunger] - NEED_MIN).abs() <= TOLERANCE);
    }

    /// UT-079 A `GoTo` heads for the nearest place of its kind and is done once the
    /// body is there, before its time is over.
    #[test]
    fn a_go_to_heads_for_the_nearest_place_and_ends_there() {
        let world = Env {
            features: vec![Feature {
                kind: FeatureKind::Water,
                pos: Vec2::new(10.0, 0.0),
                radius: 2.0,
            }],
            ..Env::new(NOWHERE)
        };
        let species = Species::diurnal(0.0);
        let go = step(StepKind::GoTo(GoToTarget::Water));
        let mut agent = eating();
        let dt = STEP_S / 10.0;
        assert_eq!(
            run_step(
                &mut agent,
                &species,
                &go,
                &world,
                dt,
                &mut Outbox::default()
            ),
            StepStatus::Running
        );
        assert_eq!(agent.goal, Some(Vec2::new(8.0, 0.0)));
        agent.pos = Vec2::new(8.0, 0.0);
        assert_eq!(
            run_step(
                &mut agent,
                &species,
                &go,
                &world,
                dt,
                &mut Outbox::default()
            ),
            StepStatus::Done
        );
    }

    /// UT-080 A `Wander` sets a goal within its stroll distance of the animal.
    #[test]
    fn a_wander_strolls_within_its_distance() {
        for seed in 0..50 {
            let mut agent = eating();
            agent.rng = crate::rng::Rng::seed(seed);
            run(&mut agent, &step(StepKind::Wander), STEP_S / 10.0);
            let distance = agent.goal.map(|goal| goal.distance(agent.pos));
            assert!(
                distance.is_some_and(|d| (WANDER_MIN_M..=WANDER_MAX_M).contains(&d)),
                "seed {seed}: {distance:?}"
            );
        }
    }

    // ---- enter_step and do_activity -----------------------------------------

    /// A `graze` activity whose first step is `first`, for `EAT_SECS`, and whose second
    /// is watching, and a species that offers it.
    fn grazing(first: StepKind) -> (Species, Activity) {
        let activity = Activity {
            need: Need::Hunger,
            curve: Curve::Linear,
            weight: 1.0,
            steps: vec![
                Step {
                    do_: first,
                    secs: EAT_SECS,
                    anim: None,
                    ability: None,
                },
                step(StepKind::Watch),
            ],
        };
        let mut species = Species::diurnal(0.0);
        species
            .activities
            .insert("graze".to_string(), activity.clone());
        (species, activity)
    }

    /// UT-062 Entering a step draws its time within the step's seconds; entering past
    /// the last step ends the activity.
    #[test]
    fn entering_a_step_draws_its_time_and_past_the_end_ends_the_activity() {
        let (_, activity) = grazing(StepKind::Eat);
        let mut agent = Agent::calm();
        enter_step(&mut agent, "graze", &activity, 0);
        let AgentState::InActivity { act, step, t_left } = &agent.state else {
            panic!("the animal is in the activity");
        };
        assert_eq!((act.as_str(), *step), ("graze", 0));
        assert!((EAT_SECS.0..EAT_SECS.1).contains(t_left), "t_left {t_left}");

        enter_step(&mut agent, "graze", &activity, activity.steps.len());
        assert_eq!(agent.state, AgentState::Choosing);
    }

    /// UT-243 A step that needs an ability the animal lacks is skipped, and taken
    /// once the animal has it (FR-804).
    #[test]
    fn a_step_waits_for_its_ability() {
        use crate::learning::abilities::UnlockedBy;

        let (_, mut activity) = grazing(StepKind::Eat);
        if let Some(first) = activity.steps.first_mut() {
            first.ability = Some("forage".into());
        }
        let mut agent = Agent::calm();
        enter_step(&mut agent, "graze", &activity, 0);
        assert!(matches!(
            agent.state,
            AgentState::InActivity { step: 1, .. }
        ));
        agent
            .learning
            .unlocked
            .insert("forage".into(), UnlockedBy::Experience);
        enter_step(&mut agent, "graze", &activity, 0);
        assert!(matches!(
            agent.state,
            AgentState::InActivity { step: 0, .. }
        ));
    }

    /// UT-063 An activity runs its steps in order and then goes back to choosing.
    #[test]
    fn an_activity_runs_its_steps_in_order_then_ends() {
        let (species, activity) = grazing(StepKind::Eat);
        let mut agent = Agent::calm();
        enter_step(&mut agent, "graze", &activity, 0);
        do_activity(
            &mut agent,
            &species,
            &NOWHERE,
            LONG_S,
            &mut Outbox::default(),
        );
        let on_step = |agent: &Agent| match &agent.state {
            AgentState::InActivity { step, .. } => Some(*step),
            AgentState::Choosing | AgentState::Reacting { .. } | AgentState::Dead => None,
        };
        assert_eq!(on_step(&agent), Some(1));
        do_activity(
            &mut agent,
            &species,
            &NOWHERE,
            LONG_S,
            &mut Outbox::default(),
        );
        assert_eq!(agent.state, AgentState::Choosing);
    }

    /// UT-064 A step that fails drops the activity, and the animal chooses again.
    #[test]
    fn a_failed_step_drops_the_activity() {
        let (species, activity) = grazing(StepKind::GoTo(GoToTarget::Food));
        let mut agent = Agent::calm();
        enter_step(&mut agent, "graze", &activity, 0);
        do_activity(&mut agent, &species, &NOWHERE, 1.0, &mut Outbox::default());
        assert_eq!(agent.state, AgentState::Choosing);
    }

    /// UT-169 Going for a rival heads for the nearest animal of the species within
    /// `RIVAL_SEARCH_M`; with none there the step fails and the next fight is put off
    /// by `FIGHT_COOLDOWN_S`.
    #[test]
    fn going_for_a_rival_heads_for_the_nearest_or_puts_the_fight_off() {
        let (species, activity) = grazing(StepKind::GoTo(GoToTarget::Rival));
        let rival_at = Vec2::X * (RIVAL_SEARCH_M / 2.0);
        let mut rival = Agent::calm();
        rival.id = 1;
        rival.pos = rival_at;
        let mut far = rival.clone();
        far.id = 2;
        far.pos = Vec2::X * (RIVAL_SEARCH_M * 2.0);
        let world = Env {
            neighbours: vec![Neighbour::of(&rival), Neighbour::of(&far)],
            ..Env::new(NOWHERE)
        };
        let mut agent = Agent::calm();
        enter_step(&mut agent, "graze", &activity, 0);
        do_activity(&mut agent, &species, &world, 0.1, &mut Outbox::default());
        assert_eq!((agent.goal, agent.rival), (Some(rival_at), Some(rival.id)));
        let mut alone = Agent::calm();
        enter_step(&mut alone, "graze", &activity, 0);
        do_activity(&mut alone, &species, &NOWHERE, 0.1, &mut Outbox::default());
        assert_eq!(alone.state, AgentState::Choosing);
        assert_eq!(alone.fight_cooldown_s, FIGHT_COOLDOWN_S);
    }

    /// UT-188 With no shelter about, going to a mark spot ends where the animal stands
    /// instead of failing.
    #[test]
    fn a_mark_spot_with_no_shelter_is_where_the_animal_stands() {
        let (species, activity) = grazing(StepKind::GoTo(GoToTarget::MarkSpot));
        let mut agent = Agent::calm();
        agent.pos = Vec2::new(4.0, 2.0);
        enter_step(&mut agent, "graze", &activity, 0);
        do_activity(&mut agent, &species, &NOWHERE, 0.1, &mut Outbox::default());
        assert!(matches!(
            agent.state,
            AgentState::InActivity { step: 1, .. }
        ));
    }
}
