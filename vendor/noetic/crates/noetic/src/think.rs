//! The animals of the game think and act: the ones that are due think at `think_hz`,
//! every one acts each fixed step and writes its movement intent, and what they queued
//! for one another, such as an alarm, reaches the others (API-RT-005, API-RT-010,
//! API-RT-011).
use std::collections::BTreeMap;

use bevy::prelude::*;
use noetic_core::agent::Agent;
use noetic_core::factions::update_factions;
use noetic_core::learning::Learning;
use noetic_core::relations::{PlayerAct, note_player};
use noetic_core::sim::{
    Effect, Outbox, act_agent, apply_effect, route_effects, think_agent, think_due,
};
use noetic_core::territory::decay_marks;
use noetic_core::world::game_hours;
use serde::{Deserialize, Serialize};

use crate::asset::NoeticSpecies;
use crate::nav::{MoveFailed, MoveIntent};
use crate::plugin::{NoeticClock, NoeticConfig, NoeticExtensions, NoeticSet};
use crate::sync::{AgentOrder, WorldViewCache};

// ==== Plugin =================================================================

/// Runs the Think, Act and Apply sets.
pub(crate) fn plugin(app: &mut App) {
    app.add_systems(FixedUpdate, think_system.in_set(NoeticSet::Think))
        .add_systems(FixedUpdate, act_system.in_set(NoeticSet::Act))
        .add_systems(FixedUpdate, apply_effects_system.in_set(NoeticSet::Apply))
        .add_systems(FixedUpdate, keep_learning.in_set(NoeticSet::Events))
        .add_message::<NoeticPlayerAct>()
        .add_systems(Update, apply_player_acts);
}

// ==== Messages ===============================================================

/// EVT-07 What the player did to a human, which the game writes (FR-907): the
/// human's opinion of the player moves, and the game reads it back as reputation in
/// the human's `AgentBrainState` (`agent.social.player`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoeticPlayerAct {
    pub target: Entity,
    pub act: PlayerAct,
}

// ==== Components =============================================================

/// CMP-01 An animal of the game: the species it belongs to and, if the game wants it
/// the same every run, its seed and name. Noetic adds what it needs beside it.
#[derive(Component, Debug, Clone, PartialEq, Default)]
#[require(Transform, AgentBrainState, MoveIntent)]
pub struct NoeticAgent {
    pub species: Handle<NoeticSpecies>,
    pub seed: Option<u64>,
    pub name: Option<String>,
}

/// CMP-08 The parents of a young animal the game spawns, set beside its
/// `NoeticAgent` (Q14): Noetic starts it at age 0 and gives it their instincts
/// (FR-809). Parents not loaded yet give it none.
#[derive(Component, Debug, Clone, PartialEq, Eq, Default)]
pub struct NoeticParents(pub Vec<Entity>);

/// CMP-09 An animal's age and what it learned, to save and load with the game's own
/// save file (FR-806): set beside a `NoeticAgent` as it spawns, the animal starts
/// with them; while it is there, Noetic keeps it up to date every fixed step.
#[derive(Component, Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct NoeticLearning {
    pub age_h: f32,
    pub learning: Learning,
}

/// CMP-02 The brain of one animal: its id in the agent order, once its species has
/// loaded the core agent with its needs, fear, memory and what it is doing, and what
/// it queued for the others this step.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct AgentBrainState {
    pub id: Option<u32>,
    pub agent: Option<Agent>,
    pub outbox: Outbox,
}

// ==== Systems ================================================================

/// API-RT-005 Walks the agent order and has every animal that is due this step
/// (API-COR-023) think, for the time of one stride of steps (API-COR-020).
fn think_system(
    order: Res<AgentOrder>,
    clock: Res<NoeticClock>,
    config: Res<NoeticConfig>,
    time: Res<Time<Fixed>>,
    view: Res<WorldViewCache>,
    ext: Res<NoeticExtensions>,
    species: Res<Assets<NoeticSpecies>>,
    mut agents: Query<(&NoeticAgent, &mut AgentBrainState)>,
) {
    let fixed_dt = time.timestep().as_secs_f32();
    let stride = think_stride(1.0 / fixed_dt, config.think_hz);
    let think_dt = fixed_dt * stride as f32;
    for &(id, entity) in &order.entries {
        if !think_due(id, clock.step, stride) {
            continue;
        }
        let Ok((noetic, mut brain)) = agents.get_mut(entity) else {
            continue;
        };
        // one reborrow, so the agent and its outbox can be borrowed apart
        let brain = &mut *brain;
        let (Some(agent), Some(NoeticSpecies(sp))) =
            (brain.agent.as_mut(), species.get(&noetic.species))
        else {
            continue;
        };
        think_agent(agent, sp, &view.0, &ext.0, think_dt, &mut brain.outbox);
    }
}

/// API-RT-010 Walks the agent order and has every animal act for one fixed step
/// (API-COR-021): its movement goes to `MoveIntent`, and a `MoveFailed` from the game
/// fails the move and is removed.
fn act_system(
    mut commands: Commands,
    order: Res<AgentOrder>,
    time: Res<Time<Fixed>>,
    view: Res<WorldViewCache>,
    ext: Res<NoeticExtensions>,
    species: Res<Assets<NoeticSpecies>>,
    mut agents: Query<(
        &NoeticAgent,
        &mut AgentBrainState,
        &mut MoveIntent,
        Has<MoveFailed>,
    )>,
) {
    let dt = time.timestep().as_secs_f32();
    for &(_, entity) in &order.entries {
        let Ok((noetic, mut brain, mut intent, move_failed)) = agents.get_mut(entity) else {
            continue;
        };
        if move_failed {
            commands.entity(entity).remove::<MoveFailed>();
        }
        // one reborrow, so the agent and its outbox can be borrowed apart
        let brain = &mut *brain;
        let (Some(agent), Some(NoeticSpecies(sp))) =
            (brain.agent.as_mut(), species.get(&noetic.species))
        else {
            continue;
        };
        intent.0 = act_agent(
            agent,
            sp,
            &view.0,
            &ext.0,
            dt,
            move_failed,
            &mut brain.outbox,
        );
    }
}

/// API-RT-011 Ages the scent marks of the view (API-COR-015), empties every outbox,
/// sorts what they held by (source, seq) so the order the animals ran in never
/// matters, and has each effect reach every animal in id order (API-COR-022); a scent
/// mark joins the view instead. The alarm event for the game joins with its code.
fn apply_effects_system(
    order: Res<AgentOrder>,
    time: Res<Time<Fixed>>,
    species: Res<Assets<NoeticSpecies>>,
    mut view: ResMut<WorldViewCache>,
    mut brains: Query<(&NoeticAgent, &mut AgentBrainState)>,
) {
    let hours = game_hours(&view.0, time.timestep().as_secs_f32());
    decay_marks(&mut view.0.marks, hours);
    let mut effects: Vec<Effect> = Vec::new();
    for &(_, entity) in &order.entries {
        if let Ok((_, mut brain)) = brains.get_mut(entity) {
            effects.append(&mut brain.outbox.effects);
        }
    }
    // ponytail: every effect visits every animal; the spatial grid (PF-02) joins when
    // herds of hundreds make it slow
    for effect in &route_effects(effects, &mut view.0.marks) {
        for &(_, entity) in &order.entries {
            if let Ok((noetic, mut brain)) = brains.get_mut(entity)
                && let Some(agent) = brain.agent.as_mut()
                && let Some(NoeticSpecies(sp)) = species.get(&noetic.species)
            {
                apply_effect(effect, agent, sp);
            }
        }
    }
    update_world_factions(&order, &species, &mut view, &mut brains, hours);
}

/// API-RT-011 step 3 Updates the factions of the social species from the relations
/// of their members over `hours` game hours (API-COR-030) and tells each animal its
/// faction and way of life; nothing while no social species is loaded.
fn update_world_factions(
    order: &AgentOrder,
    species: &Assets<NoeticSpecies>,
    view: &mut WorldViewCache,
    brains: &mut Query<(&NoeticAgent, &mut AgentBrainState)>,
    hours: f32,
) {
    let mut table = BTreeMap::new();
    let mut agents = Vec::new();
    for &(_, entity) in &order.entries {
        if let Ok((noetic, brain)) = brains.get(entity)
            && let Some(agent) = &brain.agent
            && let Some(NoeticSpecies(sp)) = species.get(&noetic.species)
            && sp.social.is_some()
        {
            table.insert(sp.species.clone(), sp.clone());
            agents.push((entity, agent.clone()));
        }
    }
    if table.is_empty() && view.0.factions.list.is_empty() {
        return;
    }
    let (entities, mut members): (Vec<Entity>, Vec<Agent>) = agents.into_iter().unzip();
    update_factions(&mut view.0.factions, &mut members, &table, hours);
    for (entity, member) in entities.into_iter().zip(members) {
        if let Ok((_, mut brain)) = brains.get_mut(entity)
            && let Some(agent) = brain.agent.as_mut()
        {
            agent.social.faction = member.social.faction;
            agent.social.way = member.social.way;
        }
    }
}

/// API-RT-013 Moves the opinion of the player of every human the game says the
/// player helped or hurt (FR-907); an entity with no brain yet is left out.
fn apply_player_acts(
    mut acts: MessageReader<NoeticPlayerAct>,
    mut brains: Query<&mut AgentBrainState>,
) {
    for act in acts.read() {
        if let Ok(mut brain) = brains.get_mut(act.target)
            && let Some(agent) = brain.agent.as_mut()
        {
            note_player(agent, act.act);
        }
    }
}

/// API-RT-012 Copies each animal's age and learning into its `NoeticLearning`, for
/// the animals that have one, so the game saves what is current.
fn keep_learning(mut agents: Query<(&AgentBrainState, &mut NoeticLearning)>) {
    for (brain, mut saved) in &mut agents {
        let Some(agent) = &brain.agent else {
            continue;
        };
        if saved.age_h != agent.age_h || saved.learning != agent.learning {
            saved.age_h = agent.age_h;
            saved.learning.clone_from(&agent.learning);
        }
    }
}

// ==== Helpers ================================================================

/// How many fixed steps pass between two thinks of one animal (API-COR-023):
/// `fixed_hz / think_hz` rounded, at least 1.
fn think_stride(fixed_hz: f32, think_hz: f32) -> u32 {
    if !(fixed_hz.is_finite() && think_hz > 0.0) {
        return 1;
    }
    // at least 1 and far below u32::MAX for any real rate, so the cast is exact
    (fixed_hz / think_hz).round().max(1.0) as u32
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- think_stride -------------------------------------------------------

    /// UT-101 At Bevy's 64 Hz fixed step and 10 thinks per second an animal thinks
    /// every 6 steps, and a bad rate thinks every step.
    #[test]
    fn the_stride_follows_the_rates() {
        assert_eq!(think_stride(64.0, 10.0), 6);
        assert_eq!(think_stride(64.0, 100.0), 1);
        assert_eq!(think_stride(64.0, 0.0), 1);
        assert_eq!(think_stride(f32::INFINITY, 10.0), 1);
    }

    // ---- apply_player_acts --------------------------------------------------

    /// UT-231 What the game says the player did reaches the opinion of that human,
    /// and a message for an entity with no brain is left out.
    #[test]
    fn a_player_act_reaches_the_human() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        world.init_resource::<Messages<NoeticPlayerAct>>();
        let human = world
            .spawn(AgentBrainState {
                agent: Some(Agent::new("human", 1, Vec2::ZERO)),
                ..default()
            })
            .id();
        let nobody = world.spawn_empty().id();
        for target in [human, nobody] {
            world.write_message(NoeticPlayerAct {
                target,
                act: PlayerAct::Hurt,
            });
        }
        world
            .run_system_once(apply_player_acts)
            .expect("the system runs");
        let brain = world.get::<AgentBrainState>(human);
        let hostility = brain
            .and_then(|b| b.agent.as_ref())
            .map(|a| a.social.player.hostility);
        assert!(hostility.is_some_and(|h| h > 0.0), "{hostility:?}");
    }
}
