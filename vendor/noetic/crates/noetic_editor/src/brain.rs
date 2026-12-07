//! The Brain area (SCR-02): a species' brain as a graph of blocks to edit, compiled
//! back into the `Brain` the species runs.
use std::collections::BTreeMap;

use bevy::prelude::*;

mod activity;
mod camera;
mod compile;
mod details;
mod edit;
mod growth;
mod library;
mod live;
mod model;
mod rules;
mod steps;
mod view;

use compile::compile_graph;
use model::{BrainGraph, build_graph};

use crate::project::Project;

// ==== Plugin =================================================================

/// Builds the Brain area: its graph view, the camera over it, its edits, the details
/// of the selected block, the libraries and the animal followed live.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<BrainGraphs>()
        .add_systems(Update, follow_project.run_if(resource_changed::<Project>))
        .add_plugins((
            camera::plugin,
            details::plugin,
            growth::plugin,
            edit::plugin,
            library::plugin,
            live::plugin,
            steps::plugin,
            view::plugin,
        ));
}

// ==== Resources ==============================================================

/// The brain graphs being edited, by species name. A species' graph is built from the
/// project the first time it is shown, and keeps its layout from then on.
#[derive(Resource, Debug, Clone, PartialEq, Default)]
pub(crate) struct BrainGraphs {
    pub by_species: BTreeMap<String, BrainGraph>,
}

// ==== Systems ================================================================

/// Keeps the graphs in step with the project when it changes from outside the graph
/// edits, such as an import or its undo, and shows a species that still exists.
fn follow_project(
    project: Res<Project>,
    mut graphs: ResMut<BrainGraphs>,
    mut view: ResMut<camera::GraphView>,
) {
    let next = follow(&graphs, &project);
    if graphs.by_species != next {
        graphs.by_species = next;
    }
    let gone = view
        .species
        .as_ref()
        .is_some_and(|name| !project.species.contains_key(name));
    if gone {
        *view = camera::GraphView {
            species: project.species.keys().next().cloned(),
            ..camera::GraphView::default()
        };
    }
}

// ==== Helpers ================================================================

/// The graphs of the species of `project`: each kept while it still compiles into
/// its species' brain, so its layout stays, built again when the brain changed
/// from outside, and dropped when its species is gone.
fn follow(graphs: &BrainGraphs, project: &Project) -> BTreeMap<String, BrainGraph> {
    graphs
        .by_species
        .iter()
        .filter_map(|(name, graph)| {
            let species = project.species.get(name)?;
            let still = compile_graph(graph).is_ok_and(|brain| brain == species.brain);
            let graph = if still {
                graph.clone()
            } else {
                build_graph(species)
            };
            Some((name.clone(), graph))
        })
        .collect()
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- follow -------------------------------------------------------------

    /// UT-144 A graph that still compiles to its species keeps its layout, one whose
    /// brain changed outside is built again, and one whose species is gone goes.
    #[test]
    fn the_graphs_follow_the_project() {
        let mut project = Project::new();
        let Some((name, rabbit)) = project.species.get_key_value("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let name = name.clone();
        let mut moved = build_graph(rabbit);
        for node in moved.nodes.values_mut() {
            node.pos.x += 1.0;
        }
        let graphs = BrainGraphs {
            by_species: [
                (name.clone(), moved.clone()),
                ("gone".to_string(), moved.clone()),
            ]
            .into(),
        };
        let kept = follow(&graphs, &project);
        assert_eq!(kept.get(&name), Some(&moved));
        assert!(!kept.contains_key("gone"));
        if let Some(species) = project.species.get_mut(&name) {
            species.brain.choose.options.pop();
        }
        let rebuilt = follow(&graphs, &project);
        let species = project.species.get(&name);
        assert_eq!(rebuilt.get(&name), species.map(build_graph).as_ref());
    }
}
