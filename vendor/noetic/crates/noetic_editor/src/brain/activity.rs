//! MOD-029 Editing the activities of a species (API-BRN-013, API-BRN-026): creating
//! one, changing its need, curve or weight, and renaming it everywhere it is named,
//! each an undoable edit of the species in the project and in the simulation alike.
use bevy::prelude::*;
use noetic::noetic_core::agent::AgentState;
use noetic::noetic_core::model::{Activity, Curve, Need, Species};
use thiserror::Error;

use super::BrainGraphs;
use super::compile::compile_graph;
use super::model::{BrainGraph, NodeKind, build_graph};
use crate::project::{Command, EditorCommand, Project};
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// The longest name, in characters (UI-07).
const NAME_MAX_CHARS: usize = 40;
/// The weight a new activity starts with.
const NEW_WEIGHT: f32 = 1.0;

// ==== Errors =================================================================

/// Why a name is refused (UI-07); the editor says it with MSG-029.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(super) enum NameError {
    /// Nothing but spaces.
    #[error("the name is empty")]
    Empty,
    /// More than `NAME_MAX_CHARS` characters.
    #[error("the name is too long")]
    TooLong,
    /// Another activity of the species has it.
    #[error("the name is taken")]
    Duplicate,
}

// ==== Commands ===============================================================

/// What an edit of a species' activities does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ActivityChange {
    /// API-BRN-026 Adds an empty activity to the library under this name.
    Create(String),
    /// API-BRN-013 Gives the activity of this name these settings.
    Set(String, Activity),
    /// API-BRN-013 Renames an activity everywhere: the library, the brain and the
    /// animals doing it.
    Rename { old: String, new: String },
}

/// An undoable edit of the activities of `species`: the species and its graph before
/// it, kept by `apply` for `undo`.
struct ActivityEdit {
    species: String,
    change: ActivityChange,
    before: Option<(Species, BrainGraph)>,
}

impl Command for ActivityEdit {
    fn apply(&mut self, world: &mut World) {
        let Some(species) = world
            .resource::<Project>()
            .species
            .get(&self.species)
            .cloned()
        else {
            return;
        };
        let graph = world
            .resource::<BrainGraphs>()
            .by_species
            .get(&self.species)
            .cloned()
            .unwrap_or_else(|| build_graph(&species));
        let (mut after, mut after_graph) = (species.clone(), graph.clone());
        change_activities(&mut after, &mut after_graph, &self.change);
        self.before = Some((species, graph));
        write_species(world, &self.species, after, after_graph);
        if let ActivityChange::Rename { old, new } = &self.change {
            rename_in_sim(world, &self.species, old, new);
        }
    }

    fn undo(&mut self, world: &mut World) {
        if let Some((species, graph)) = self.before.clone() {
            write_species(world, &self.species, species, graph);
            if let ActivityChange::Rename { old, new } = &self.change {
                rename_in_sim(world, &self.species, new, old);
            }
        }
    }
}

/// The history change that makes `change` on the activities of `species`.
pub(super) fn activity_edit(species: &str, change: ActivityChange) -> EditorCommand {
    EditorCommand::Do(Box::new(ActivityEdit {
        species: species.to_string(),
        change,
        before: None,
    }))
}

// ==== Helpers ================================================================

/// Writes `species` and its `graph` in the project, the graphs and the running
/// simulation alike.
fn write_species(world: &mut World, name: &str, species: Species, graph: BrainGraph) {
    world
        .resource_mut::<Project>()
        .species
        .insert(name.to_string(), species.clone());
    world
        .resource_mut::<SimHost>()
        .world
        .species
        .insert(name.to_string(), species);
    world
        .resource_mut::<BrainGraphs>()
        .by_species
        .insert(name.to_string(), graph);
}

/// Makes `change` on `species` and its `graph`; a rename recompiles the brain from
/// the renamed graph.
fn change_activities(species: &mut Species, graph: &mut BrainGraph, change: &ActivityChange) {
    match change {
        ActivityChange::Create(name) => {
            species.activities.insert(
                name.clone(),
                Activity {
                    need: Need::Hunger,
                    curve: Curve::Linear,
                    weight: NEW_WEIGHT,
                    steps: Vec::new(),
                },
            );
        }
        ActivityChange::Set(name, activity) => {
            if let Some(found) = species.activities.get_mut(name) {
                *found = activity.clone();
            }
        }
        ActivityChange::Rename { old, new } => {
            let Some(activity) = species.activities.remove(old) else {
                return;
            };
            species.activities.insert(new.clone(), activity);
            for node in graph.nodes.values_mut() {
                if let NodeKind::Activity(name) = &mut node.kind
                    && name == old
                {
                    name.clone_from(new);
                }
            }
            match compile_graph(graph) {
                Ok(brain) => species.brain = brain,
                Err(error) => error!("the brain of {} does not compile: {error}", species.species),
            }
        }
    }
}

/// Renames the activity `old` to `new` for the animals of `species` doing it, so
/// they carry on.
fn rename_in_sim(world: &mut World, species: &str, old: &str, new: &str) {
    for agent in &mut world.resource_mut::<SimHost>().world.agents {
        if agent.species == species
            && let AgentState::InActivity { act, .. } = &mut agent.state
            && act == old
        {
            *act = new.to_string();
        }
    }
}

/// API-PRJ-002 step 1 The name `typed`, trimmed, if it may name an activity: not
/// empty, at most `NAME_MAX_CHARS` characters, and not one of `taken` unless it is
/// the activity's own name `own`.
pub(super) fn check_name<'a>(
    typed: &str,
    taken: impl IntoIterator<Item = &'a String>,
    own: Option<&str>,
) -> Result<String, NameError> {
    let name = typed.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > NAME_MAX_CHARS {
        return Err(NameError::TooLong);
    }
    if Some(name) != own && taken.into_iter().any(|other| other == name) {
        return Err(NameError::Duplicate);
    }
    Ok(name.to_string())
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn rabbit() -> Species {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        rabbit.clone()
    }

    // ---- check_name ---------------------------------------------------------

    /// UT-016 Another activity's name is refused, while keeping its own is fine.
    #[test]
    fn a_name_in_use_is_refused() {
        let rabbit = rabbit();
        let taken = rabbit.activities.keys();
        assert_eq!(
            check_name("drink", taken.clone(), Some("graze")),
            Err(NameError::Duplicate)
        );
        assert_eq!(
            check_name(" graze ", taken, Some("graze")),
            Ok("graze".to_string())
        );
    }

    /// UT-017 A name of spaces is empty, and one past the limit is too long.
    #[test]
    fn an_empty_or_long_name_is_refused() {
        let none: [String; 0] = [];
        assert_eq!(check_name("   ", &none, None), Err(NameError::Empty));
        let long = "a".repeat(NAME_MAX_CHARS + 1);
        assert_eq!(check_name(&long, &none, None), Err(NameError::TooLong));
    }

    // ---- change_activities --------------------------------------------------

    /// UT-134 A rename moves the activity in the library, the brain graph and the
    /// compiled brain alike, keeping its settings.
    #[test]
    fn a_rename_reaches_library_graph_and_brain() {
        let mut rabbit = rabbit();
        let mut graph = build_graph(&rabbit);
        let graze = rabbit.activities.get("graze").cloned();
        let rename = ActivityChange::Rename {
            old: "graze".to_string(),
            new: "nibble".to_string(),
        };
        change_activities(&mut rabbit, &mut graph, &rename);
        assert!(!rabbit.activities.contains_key("graze"));
        assert_eq!(rabbit.activities.get("nibble").cloned(), graze);
        assert!(rabbit.brain.choose.options.contains(&"nibble".to_string()));
        assert!(!rabbit.brain.choose.options.contains(&"graze".to_string()));
        assert!(
            graph
                .nodes
                .values()
                .any(|node| node.kind == NodeKind::Activity("nibble".to_string()))
        );
    }
}
