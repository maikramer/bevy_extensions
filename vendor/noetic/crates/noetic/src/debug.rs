//! Remote debug (FR-605, IF-02): with the `debug` feature the game answers the editor's
//! BRP requests on 127.0.0.1:15702 with what its animals are doing. Only the read-only
//! methods are kept (SEC-01). The answers are plain types here, built without the
//! feature, so the editor reads the same types the game writes.
use std::collections::BTreeMap;

use noetic_core::agent::{Agent, AgentState};
use noetic_core::model::Need;
use serde::{Deserialize, Serialize};

#[cfg(feature = "debug")]
use bevy::prelude::*;
#[cfg(feature = "debug")]
use bevy::remote::builtin_methods::RPC_DISCOVER_METHOD;
#[cfg(feature = "debug")]
use bevy::remote::http::RemoteHttpPlugin;
#[cfg(feature = "debug")]
use bevy::remote::{BrpError, BrpResult, RemoteMethods, RemotePlugin};
#[cfg(feature = "debug")]
use serde_json::Value;

#[cfg(feature = "debug")]
use crate::plugin::NoeticExtensions;
#[cfg(feature = "debug")]
use crate::sync::AgentOrder;
#[cfg(feature = "debug")]
use crate::think::AgentBrainState;

// ==== Config =================================================================

/// The BRP method that lists the animals of the game.
pub const AGENTS_METHOD: &str = "noetic.agents";
/// The BRP method that tells what one animal feels and does.
pub const AGENT_STATE_METHOD: &str = "noetic.agent_state";
/// The BRP method that names the extensions the game registered (IF-06).
pub const EXTENSIONS_METHOD: &str = "noetic.extensions";

// ==== Plugin =================================================================

/// API-RT-007 Serves the Noetic methods over BRP on Bevy's default address, and keeps
/// only them and `rpc.discover`: Bevy's own methods can write to the world, and
/// remote debug only reads it (SEC-01). A game that adds `RemotePlugin` itself cannot
/// use this feature as well, since Bevy refuses a plugin added twice.
#[cfg(feature = "debug")]
pub(crate) fn plugin(app: &mut App) {
    app.add_plugins((
        RemotePlugin::default()
            .with_method_main(AGENTS_METHOD, noetic_agents)
            .with_method_main(AGENT_STATE_METHOD, noetic_agent_state)
            .with_method_main(EXTENSIONS_METHOD, noetic_extensions),
        RemoteHttpPlugin::default(),
    ));
    keep_read_only(app.world_mut());
    if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
        keep_read_only(render.world_mut());
    }
    info!("noetic: remote debug on 127.0.0.1:15702");
}

// ==== Answers ================================================================

/// What an animal is doing, as remote debug shows it: the core state without its
/// timers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doing {
    Choosing,
    Activity { name: String, step: usize },
    Reacting { node: String },
    Dead,
}

impl From<&AgentState> for Doing {
    fn from(state: &AgentState) -> Self {
        match state {
            AgentState::Choosing => Doing::Choosing,
            AgentState::InActivity { act, step, .. } => Doing::Activity {
                name: act.clone(),
                step: *step,
            },
            AgentState::Reacting { node, .. } => Doing::Reacting { node: node.clone() },
            AgentState::Dead => Doing::Dead,
        }
    }
}

/// One animal as `noetic.agents` lists it: its id, name, species, where it stands on
/// the ground plane and what it is doing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSummary {
    pub id: u32,
    pub name: Option<String>,
    pub species: String,
    pub position: [f32; 2],
    pub doing: Doing,
}

impl AgentSummary {
    /// The summary of `agent`.
    pub fn of(agent: &Agent) -> Self {
        AgentSummary {
            id: agent.id,
            name: agent.name.clone(),
            species: agent.species.clone(),
            position: agent.pos.to_array(),
            doing: Doing::from(&agent.state),
        }
    }
}

/// What `noetic.agent_state` answers about one animal: its needs, fear and health,
/// what it is doing, and what it remembers of the player and of its frights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentReport {
    pub id: u32,
    pub needs: BTreeMap<Need, f32>,
    pub fear: f32,
    pub health: f32,
    pub doing: Doing,
    pub habituation: f32,
    pub scare_spots: usize,
}

impl AgentReport {
    /// The report of `agent`.
    pub fn of(agent: &Agent) -> Self {
        AgentReport {
            id: agent.id,
            needs: agent.needs.iter().map(|(need, &v)| (need, v)).collect(),
            fear: agent.fear,
            health: agent.health,
            doing: Doing::from(&agent.state),
            habituation: agent.memory.habituation,
            scare_spots: agent.memory.scare_spots.len(),
        }
    }
}

/// The parameters of `noetic.agent_state`: which animal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStateParams {
    pub id: u32,
}

// ==== Systems ================================================================

/// API-RT-007 `noetic.agents`: every animal with a brain, in id order.
#[cfg(feature = "debug")]
fn noetic_agents(
    In(_): In<Option<Value>>,
    order: Res<AgentOrder>,
    brains: Query<&AgentBrainState>,
) -> BrpResult {
    let list: Vec<AgentSummary> = order
        .entries
        .iter()
        .filter_map(|&(_, entity)| brains.get(entity).ok()?.agent.as_ref())
        .map(AgentSummary::of)
        .collect();
    serde_json::to_value(list).map_err(BrpError::internal)
}

/// API-RT-007 `noetic.agent_state`: the report of the animal of `{"id": n}`.
#[cfg(feature = "debug")]
fn noetic_agent_state(
    In(params): In<Option<Value>>,
    order: Res<AgentOrder>,
    brains: Query<&AgentBrainState>,
) -> BrpResult {
    let AgentStateParams { id } = params
        .map(serde_json::from_value)
        .transpose()
        .map_err(BrpError::internal)?
        .ok_or_else(|| BrpError::internal("noetic.agent_state needs {\"id\": n}"))?;
    let agent = order
        .entries
        .iter()
        .find(|&&(entry, _)| entry == id)
        .and_then(|&(_, entity)| brains.get(entity).ok()?.agent.as_ref())
        .ok_or_else(|| BrpError::internal(format!("no animal with id {id}")))?;
    serde_json::to_value(AgentReport::of(agent)).map_err(BrpError::internal)
}

/// API-RT-007 `noetic.extensions`: the names the game registered, by kind, so the
/// editor can offer its actions as nodes (IF-06).
#[cfg(feature = "debug")]
fn noetic_extensions(In(_): In<Option<Value>>, ext: Option<Res<NoeticExtensions>>) -> BrpResult {
    let names = ext.map(|ext| ext.0.names()).unwrap_or_default();
    serde_json::to_value(names).map_err(BrpError::internal)
}

// ==== Helpers ================================================================

/// Drops every BRP method of `world` but discovery and Noetic's own.
#[cfg(feature = "debug")]
fn keep_read_only(world: &mut World) {
    let Some(mut methods) = world.get_resource_mut::<RemoteMethods>() else {
        return;
    };
    let mut kept = RemoteMethods::new();
    for name in [
        RPC_DISCOVER_METHOD,
        AGENTS_METHOD,
        AGENT_STATE_METHOD,
        EXTENSIONS_METHOD,
    ] {
        if let Some(&id) = methods.get(name) {
            kept.insert(name, id);
        }
    }
    *methods = kept;
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use bevy::math::Vec2;

    use super::*;

    // ---- answers ------------------------------------------------------------

    /// UT-191 What remote debug says of an animal is what the core holds: its place,
    /// what it is doing without its timer, and every need.
    #[test]
    fn the_answers_follow_the_agent() {
        let mut agent = Agent::new("rabbit", 7, Vec2::new(1.0, 2.0));
        agent.id = 4;
        agent.state = AgentState::Reacting {
            node: "freeze".into(),
            t_left: 1.5,
        };
        let summary = AgentSummary::of(&agent);
        assert_eq!(summary.position, [1.0, 2.0]);
        assert_eq!(
            summary.doing,
            Doing::Reacting {
                node: "freeze".into()
            }
        );
        let report = AgentReport::of(&agent);
        assert_eq!(report.id, 4);
        assert_eq!(report.needs.len(), agent.needs.len());
        assert_eq!(
            report.needs.get(&Need::Hunger),
            Some(&agent.needs[Need::Hunger])
        );
    }

    // ---- plugin -------------------------------------------------------------

    /// UT-192 Remote debug serves discovery and Noetic's three methods, and none of
    /// Bevy's methods that write to the world (SEC-01).
    #[cfg(feature = "debug")]
    #[test]
    fn remote_debug_serves_only_reading_methods() {
        let mut app = App::new();
        plugin(&mut app);
        let mut names = app.world().resource::<RemoteMethods>().methods();
        names.sort();
        assert_eq!(
            names,
            [
                AGENT_STATE_METHOD,
                AGENTS_METHOD,
                EXTENSIONS_METHOD,
                RPC_DISCOVER_METHOD
            ]
        );
    }

    /// UT-193 `noetic.agent_state` answers the animal of the id it is asked for, and
    /// an error for an id no animal has.
    #[cfg(feature = "debug")]
    #[test]
    fn the_state_answers_the_animal_asked_for() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        let mut agent = Agent::new("rabbit", 7, Vec2::ZERO);
        agent.id = 3;
        agent.fear = 42.0;
        let entity = world
            .spawn(AgentBrainState {
                id: Some(3),
                agent: Some(agent),
                ..default()
            })
            .id();
        let mut order = AgentOrder::default();
        order.entries.push((3, entity));
        world.insert_resource(order);
        let ask = |id: u32| Some(serde_json::json!({ "id": id }));
        let answer = world
            .run_system_once_with(noetic_agent_state, ask(3))
            .expect("the system runs");
        let report: AgentReport =
            serde_json::from_value(answer.expect("animal 3 is known")).expect("a report");
        assert!((report.fear - 42.0).abs() < 1e-6);
        let missing = world
            .run_system_once_with(noetic_agent_state, ask(9))
            .expect("the system runs");
        assert!(missing.is_err());
    }
}
