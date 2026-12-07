//! From the game's scene to what Noetic sees: the clock moves on, the marked places
//! and the player are read into the world view, new animals get their id and their
//! brain, and every animal's position is read back from its `Transform` and copied into
//! the view, so each sees the others where the step began (API-RT-004).
use bevy::prelude::*;
use noetic_core::agent::{Agent, AgentState};
use noetic_core::learning::abilities::born_of;
use noetic_core::world::{
    Clock, Env, Feature, FeatureKind, HOURS_PER_DAY, Neighbour, Stimulus, StimulusKind, WorldView,
    light_level, motion_at,
};

use crate::asset::NoeticSpecies;
use crate::plugin::{NoeticClock, NoeticConfig, NoeticSet};
use crate::think::{AgentBrainState, NoeticAgent, NoeticLearning, NoeticParents};

// ==== Config =================================================================

/// Odd multiplier that spreads the seeds of animals the game gave none, so that
/// neighbouring ids draw unrelated numbers.
const SEED_SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;
/// How far an animal must move in one step for its heading to follow, in metres.
const HEADING_MIN_M: f32 = 1e-4;

// ==== Plugin =================================================================

/// Keeps the world view and the agent order in step with the game, first in every
/// fixed step.
pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<WorldViewCache>()
        .init_resource::<AgentOrder>()
        .add_systems(
            FixedUpdate,
            (
                advance_clock,
                sync_world,
                register_agents,
                read_positions,
                sync_neighbours,
            )
                .chain()
                .in_set(NoeticSet::Sync),
        );
}

// ==== Components =============================================================

/// Defines one CMP-03 marker: a place of the game an animal can look for, a zone with
/// a radius around the entity's `Transform`.
macro_rules! world_marker {
    ($(#[$doc:meta])* $name:ident => $kind:expr) => {
        $(#[$doc])*
        #[derive(Component, Debug, Clone, Copy, PartialEq)]
        #[require(Transform)]
        pub struct $name {
            /// How far the zone reaches from the entity, in metres.
            pub radius: f32,
        }

        impl $name {
            /// The kind of place this marker stands for.
            pub const KIND: FeatureKind = $kind;
        }
    };
}

world_marker!(
    /// CMP-03 Water an animal can drink: a pond, a trough, a stretch of river.
    WaterSource => FeatureKind::Water
);
world_marker!(
    /// CMP-03 Food an animal can eat: grass, clover, acorns.
    Food => FeatureKind::Food
);
world_marker!(
    /// CMP-03 A burrow, the shelter of the animals that dig.
    Burrow => FeatureKind::Burrow
);
world_marker!(
    /// CMP-03 A bush an animal can hide in.
    Bush => FeatureKind::Bush
);
world_marker!(
    /// CMP-03 A tree a bird perches in.
    Tree => FeatureKind::Tree
);
world_marker!(
    /// CMP-03 Mud an animal wallows in.
    Mud => FeatureKind::Mud
);
world_marker!(
    /// CMP-03 Tall grass or brush that hides a target keeping still.
    Cover => FeatureKind::Cover
);
world_marker!(
    /// CMP-03 A human's home: a house, a hut, a camp.
    Home => FeatureKind::Home
);

/// CMP-04 The player, whom the animals see and fear. Noetic works out how they move
/// from their `Transform`, and whether they are in a `Cover` zone.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
#[require(Transform)]
pub struct NoeticPlayer {
    last: Option<Vec2>,
}

// ==== Resources ==============================================================

/// RES-02 What the animals see of the game this fixed step: the clock, the marked
/// places, the player and the animals. Every animal thinks against the same copy
/// (NFR-02).
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct WorldViewCache(pub Env);

impl Default for WorldViewCache {
    fn default() -> Self {
        WorldViewCache(Env::new(Clock {
            hour: 0.0,
            secs_per_game_hour: 0.0,
        }))
    }
}

/// RES-13 The animals in id order, which Think, Act and Apply walk so that the game
/// runs the same every time (PF-09), and the id the next new animal gets.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentOrder {
    pub entries: Vec<(u32, Entity)>,
    next_id: u32,
}

// ==== Systems ================================================================

/// PRC-01 Moves the game clock on by one fixed step and counts the step.
fn advance_clock(time: Res<Time>, config: Res<NoeticConfig>, mut clock: ResMut<NoeticClock>) {
    let secs = config.secs_per_game_hour;
    let hours = if secs > 0.0 {
        time.delta_secs() / secs
    } else {
        0.0
    };
    clock.hour = (clock.hour + hours).rem_euclid(HOURS_PER_DAY);
    clock.light = light_level(clock.hour);
    clock.step += 1;
}

/// API-RT-004 steps 1–3 Rebuilds the world view: the clock, every marked place and
/// the player, how they move and whether they are in cover.
fn sync_world(
    time: Res<Time>,
    config: Res<NoeticConfig>,
    clock: Res<NoeticClock>,
    places: Query<(
        &GlobalTransform,
        AnyOf<(
            &WaterSource,
            &Food,
            &Burrow,
            &Bush,
            &Tree,
            &Mud,
            &Cover,
            &Home,
        )>,
    )>,
    mut players: Query<(&GlobalTransform, &mut NoeticPlayer)>,
    mut view: ResMut<WorldViewCache>,
) {
    let env = &mut view.0;
    env.clock = Clock {
        hour: clock.hour,
        secs_per_game_hour: config.secs_per_game_hour,
    };
    env.features.clear();
    for (transform, markers) in &places {
        let pos = config.ground.to_ground(transform.translation());
        let (water, food, burrow, bush, tree, mud, cover, home) = markers;
        let found = [
            water.map(|m| (WaterSource::KIND, m.radius)),
            food.map(|m| (Food::KIND, m.radius)),
            burrow.map(|m| (Burrow::KIND, m.radius)),
            bush.map(|m| (Bush::KIND, m.radius)),
            tree.map(|m| (Tree::KIND, m.radius)),
            mud.map(|m| (Mud::KIND, m.radius)),
            cover.map(|m| (Cover::KIND, m.radius)),
            home.map(|m| (Home::KIND, m.radius)),
        ];
        for (kind, radius) in found.into_iter().flatten() {
            env.features.push(Feature { kind, pos, radius });
        }
    }
    env.stimuli.clear();
    let dt = time.delta_secs();
    for (transform, mut player) in &mut players {
        let pos = config.ground.to_ground(transform.translation());
        let speed = match player.last {
            Some(last) if dt > 0.0 => last.distance(pos) / dt,
            _ => 0.0,
        };
        player.last = Some(pos);
        let in_cover = env.nearest(FeatureKind::Cover, pos, 0.0).is_some();
        env.stimuli.push(Stimulus {
            kind: StimulusKind::Player,
            pos,
            motion: motion_at(speed),
            in_cover,
        });
    }
}

/// API-RT-004 step 5 Gives every new animal the next id, those spawned in the same
/// step in `Entity` order, drops the ones despawned from the order, and gives an
/// animal its brain once its species has loaded: a young one with `NoeticParents` is
/// born of them (FR-809), and one with `NoeticLearning` takes up its age and
/// learning (FR-806).
fn register_agents(
    config: Res<NoeticConfig>,
    species: Res<Assets<NoeticSpecies>>,
    mut order: ResMut<AgentOrder>,
    mut removed: RemovedComponents<NoeticAgent>,
    mut agents: Query<(
        Entity,
        &NoeticAgent,
        &GlobalTransform,
        &mut AgentBrainState,
        Option<&NoeticParents>,
        Option<&NoeticLearning>,
    )>,
) {
    let gone: Vec<Entity> = removed.read().collect();
    if !gone.is_empty() {
        order.entries.retain(|(_, entity)| !gone.contains(entity));
    }
    let mut new: Vec<Entity> = agents
        .iter()
        .filter(|(_, _, _, brain, ..)| brain.id.is_none())
        .map(|(entity, ..)| entity)
        .collect();
    new.sort();
    for entity in new {
        let id = order.next_id;
        order.next_id += 1;
        order.entries.push((id, entity));
        if let Ok((_, _, _, mut brain, ..)) = agents.get_mut(entity) {
            brain.id = Some(id);
        }
    }
    // the parents are read before any brain is written, as one query holds them all
    let parents_of: Vec<(Entity, Vec<Agent>)> = agents
        .iter()
        .filter(|(_, _, _, brain, ..)| brain.agent.is_none())
        .filter_map(|(entity, _, _, _, parents, _)| {
            let parents = parents?.0.iter().filter_map(|&parent| {
                agents
                    .get(parent)
                    .ok()
                    .and_then(|(_, _, _, brain, ..)| brain.agent.clone())
            });
            Some((entity, parents.collect()))
        })
        .collect();
    for (entity, agent, transform, mut brain, _, saved) in &mut agents {
        let (Some(id), None) = (brain.id, &brain.agent) else {
            continue;
        };
        let Some(NoeticSpecies(sp)) = species.get(&agent.species) else {
            continue;
        };
        let seed = agent
            .seed
            .unwrap_or_else(|| u64::from(id).wrapping_add(1).wrapping_mul(SEED_SPREAD));
        let pos = config.ground.to_ground(transform.translation());
        let mut born = Agent::spawn(id, &sp.species, sp, seed, pos);
        if let Some((_, parents)) = parents_of.iter().find(|(young, _)| *young == entity) {
            born_of(&mut born, &parents.iter().collect::<Vec<_>>());
        }
        if let Some(saved) = saved {
            born.age_h = saved.age_h;
            born.learning.clone_from(&saved.learning);
        }
        brain.agent = Some(born);
    }
}

/// API-RT-004 step 4 Reads every animal's position back from its `Transform`, where
/// the game moved it, and turns its heading the way it went.
fn read_positions(
    config: Res<NoeticConfig>,
    mut agents: Query<(&GlobalTransform, &mut AgentBrainState)>,
) {
    for (transform, mut brain) in &mut agents {
        let Some(agent) = brain.agent.as_mut() else {
            continue;
        };
        let pos = config.ground.to_ground(transform.translation());
        let moved = pos - agent.pos;
        if moved.length() > HEADING_MIN_M {
            agent.heading = moved.normalize();
        }
        agent.pos = pos;
    }
}

/// API-RT-004 step 1, PF-02 Copies every living animal with a brain into the view in
/// id order, where it stands now, so the herd sees its leader where the step began.
fn sync_neighbours(
    order: Res<AgentOrder>,
    species: Res<Assets<NoeticSpecies>>,
    agents: Query<(&AgentBrainState, &NoeticAgent)>,
    mut view: ResMut<WorldViewCache>,
) {
    view.0.neighbours = order
        .entries
        .iter()
        .filter_map(|&(_, entity)| {
            let (brain, agent) = agents.get(entity).ok()?;
            let model = species.get(&agent.species).map(|NoeticSpecies(sp)| sp);
            Some((brain.agent.as_ref()?, model))
        })
        .filter(|(agent, _)| agent.state != AgentState::Dead)
        .map(|(agent, model)| Neighbour::of_in(agent, model))
        .collect();
}
