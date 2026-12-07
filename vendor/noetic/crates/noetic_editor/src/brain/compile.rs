//! MOD-030 From the brain graph back to the `Brain` the species runs (FR-101): only
//! what Root leads to, with the weights and the order of the connections.
use std::collections::{BTreeMap, BTreeSet};

use noetic::noetic_core::model::{Brain, ChooseSpec, ReactionNode, ThreatBranch, WeightedRef};
use thiserror::Error;

use super::model::{BrainGraph, FixedKind, NodeId, NodeKind};
use super::rules::reachable_from;

// ==== Errors =================================================================

/// ERR-09 Why a graph does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum CompileError {
    /// Its connections run around a loop. `validate_connection` refuses the one that
    /// would close it, so only a graph built some other way gets here.
    #[error("the brain graph has a loop")]
    Cycle,
}

// ==== Helpers ================================================================

/// API-BRN-002 The `Brain` of `graph`: Threat's connections are the first reactions,
/// every reaction Root leads to keeps its own, and Choose's activities are the
/// options. Loose blocks are left out.
pub(crate) fn compile_graph(graph: &BrainGraph) -> Result<Brain, CompileError> {
    let reached = graph
        .fixed(FixedKind::Root)
        .map(|root| reachable_from(graph, root))
        .unwrap_or_default();
    if has_cycle(graph, &reached) {
        return Err(CompileError::Cycle);
    }
    let reaction_refs = |from: NodeId| -> Vec<WeightedRef> {
        graph
            .out_edges(from)
            .filter_map(
                |edge| match graph.nodes.get(&edge.to).map(|node| &node.kind) {
                    Some(NodeKind::Reaction { id, .. }) => Some((id.clone(), edge.weight)),
                    _ => None,
                },
            )
            .collect()
    };
    let mut threat = ThreatBranch::default();
    let mut choose = ChooseSpec {
        options: Vec::new(),
        ..ChooseSpec::default()
    };
    for &id in &reached {
        let Some(node) = graph.nodes.get(&id) else {
            continue;
        };
        match &node.kind {
            NodeKind::Threat => threat.first = reaction_refs(id),
            NodeKind::Reaction { id: name, reaction } => {
                threat.reactions.insert(
                    name.clone(),
                    ReactionNode {
                        do_: reaction.clone(),
                        next: reaction_refs(id),
                    },
                );
            }
            NodeKind::Choose { noise } => {
                choose.noise = *noise;
                choose.options = graph
                    .out_edges(id)
                    .filter_map(|edge| match graph.nodes.get(&edge.to).map(|n| &n.kind) {
                        Some(NodeKind::Activity(name)) => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
            }
            NodeKind::Root | NodeKind::Activity(_) => {}
        }
    }
    Ok(Brain { threat, choose })
}

/// Whether the connections among the `blocks` run around a loop: a block that leads
/// back to itself.
fn has_cycle(graph: &BrainGraph, blocks: &BTreeSet<NodeId>) -> bool {
    // ponytail: one search per block, fine for a few dozen blocks; a single
    // depth-first pass with colours if graphs ever grow to thousands
    let lead_to: BTreeMap<NodeId, Vec<NodeId>> = blocks
        .iter()
        .map(|&id| (id, graph.out_edges(id).map(|edge| edge.to).collect()))
        .collect();
    blocks.iter().any(|&start| {
        lead_to
            .get(&start)
            .into_iter()
            .flatten()
            .any(|&next| reachable_from(graph, next).contains(&start))
    })
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use bevy::prelude::*;
    use noetic::noetic_core::model::Reaction;

    use super::*;
    use crate::brain::model::build_graph;
    use crate::project::Project;

    // ---- compile_graph ------------------------------------------------------

    /// UT-013 The rabbit's brain, built into a graph and compiled back, is the brain
    /// it started as.
    #[test]
    fn the_rabbit_compiles_back_to_itself() {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        assert_eq!(
            compile_graph(&build_graph(rabbit)),
            Ok(rabbit.brain.clone())
        );
    }

    /// UT-123 A loose reaction is left out of the brain, and a graph whose
    /// connections run around a loop does not compile.
    #[test]
    fn loose_blocks_are_left_out_and_a_loop_does_not_compile() {
        let mut graph = BrainGraph::new(0.0);
        let (Some(root), Some(threat)) =
            (graph.fixed(FixedKind::Root), graph.fixed(FixedKind::Threat))
        else {
            panic!("a new graph has its fixed blocks");
        };
        let mut reaction = |id: &str| {
            graph.add_node(
                NodeKind::Reaction {
                    id: id.to_string(),
                    reaction: Reaction::Hide,
                },
                Vec2::ZERO,
            )
        };
        let a = reaction("a");
        let b = reaction("b");
        let loose = reaction("loose");
        graph.push_edge(root, threat, 100);
        graph.push_edge(threat, a, 100);
        graph.push_edge(a, b, 100);
        graph.push_edge(loose, a, 100);
        let brain = compile_graph(&graph);
        assert!(
            brain.is_ok_and(|brain| !brain.threat.reactions.contains_key("loose")
                && brain.threat.reactions.len() == 2)
        );
        graph.push_edge(b, a, 100);
        assert_eq!(compile_graph(&graph), Err(CompileError::Cycle));
    }
}
