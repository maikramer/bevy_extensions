//! MOD-034 What may connect to what in a brain graph (FR-103), and which blocks are
//! left out of it (FR-104).
use std::collections::{BTreeSet, VecDeque};

use thiserror::Error;

use super::model::{BrainGraph, FixedKind, NodeId, NodeKind};

// ==== Errors =================================================================

/// ERR-05 Why a connection is refused; the editor says it with MSG-023, MSG-001 or
/// MSG-024.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum ConnectError {
    /// The block `from` cannot lead to the block `to`, or one of them is gone.
    #[error("block {from:?} cannot connect to block {to:?}")]
    Kind { from: NodeId, to: NodeId },
    /// The connection would close a loop.
    #[error("the connection would make a loop")]
    Cycle,
    /// The two blocks are already connected.
    #[error("the blocks are already connected")]
    Duplicate,
    /// A block cannot lead to itself.
    #[error("a block cannot connect to itself")]
    SelfLoop,
}

// ==== Helpers ================================================================

/// API-BRN-005 Whether `from` may connect to `to`: Root leads to Threat and Choose,
/// Threat and reactions to reactions, Choose to activities; never a block to itself,
/// twice, or around a loop.
pub(crate) fn validate_connection(
    graph: &BrainGraph,
    from: NodeId,
    to: NodeId,
) -> Result<(), ConnectError> {
    let (Some(source), Some(target)) = (graph.nodes.get(&from), graph.nodes.get(&to)) else {
        return Err(ConnectError::Kind { from, to });
    };
    let allowed = matches!(
        (&source.kind, &target.kind),
        (NodeKind::Root, NodeKind::Threat | NodeKind::Choose { .. })
            | (
                NodeKind::Threat | NodeKind::Reaction { .. },
                NodeKind::Reaction { .. }
            )
            | (NodeKind::Choose { .. }, NodeKind::Activity(_))
    );
    if !allowed {
        return Err(ConnectError::Kind { from, to });
    }
    if from == to {
        return Err(ConnectError::SelfLoop);
    }
    if graph.out_edges(from).any(|edge| edge.to == to) {
        return Err(ConnectError::Duplicate);
    }
    if reachable_from(graph, to).contains(&from) {
        return Err(ConnectError::Cycle);
    }
    Ok(())
}

/// API-BRN-006 The blocks Root does not lead to, by id: they are left out of the
/// compiled brain.
pub(crate) fn find_loose(graph: &BrainGraph) -> Vec<NodeId> {
    let reached = graph
        .fixed(FixedKind::Root)
        .map(|root| reachable_from(graph, root))
        .unwrap_or_default();
    graph
        .nodes
        .keys()
        .filter(|id| !reached.contains(id))
        .copied()
        .collect()
}

/// Every block the connections lead to from `start`, `start` included.
pub(crate) fn reachable_from(graph: &BrainGraph, start: NodeId) -> BTreeSet<NodeId> {
    let mut reached = BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(from) = queue.pop_front() {
        for edge in graph.out_edges(from) {
            if reached.insert(edge.to) {
                queue.push_back(edge.to);
            }
        }
    }
    reached
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use bevy::prelude::*;
    use noetic::noetic_core::model::Reaction;

    use super::*;

    /// A graph with its fixed blocks unconnected and two reactions, `a` and `b`.
    fn graph() -> (BrainGraph, NodeId, NodeId) {
        let mut graph = BrainGraph::new(0.0);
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
        (graph, a, b)
    }

    fn fixed(graph: &BrainGraph, kind: FixedKind) -> NodeId {
        graph.fixed(kind).unwrap_or_default()
    }

    // ---- validate_connection ------------------------------------------------

    /// UT-008 Root may lead to Threat.
    #[test]
    fn root_leads_to_threat() {
        let (graph, ..) = graph();
        let root = fixed(&graph, FixedKind::Root);
        let threat = fixed(&graph, FixedKind::Threat);
        assert_eq!(validate_connection(&graph, root, threat), Ok(()));
    }

    /// UT-009 Choose leads to activities only, never to a reaction.
    #[test]
    fn choose_never_leads_to_a_reaction() {
        let (graph, a, _) = graph();
        let choose = fixed(&graph, FixedKind::Choose);
        assert_eq!(
            validate_connection(&graph, choose, a),
            Err(ConnectError::Kind {
                from: choose,
                to: a
            })
        );
    }

    /// UT-010 Once reaction A leads to B, B may not lead back to A.
    #[test]
    fn a_loop_is_refused() {
        let (mut graph, a, b) = graph();
        graph.push_edge(a, b, 100);
        assert_eq!(validate_connection(&graph, b, a), Err(ConnectError::Cycle));
    }

    /// UT-011 Two blocks connect once, and no block connects to itself.
    #[test]
    fn a_duplicate_or_a_self_loop_is_refused() {
        let (mut graph, a, b) = graph();
        graph.push_edge(a, b, 100);
        assert_eq!(
            validate_connection(&graph, a, b),
            Err(ConnectError::Duplicate)
        );
        assert_eq!(
            validate_connection(&graph, a, a),
            Err(ConnectError::SelfLoop)
        );
    }

    // ---- find_loose ---------------------------------------------------------

    /// UT-012 A reaction nothing leads to is loose, and the blocks Root reaches are
    /// not.
    #[test]
    fn a_block_nothing_leads_to_is_loose() {
        let (mut graph, a, b) = graph();
        let root = fixed(&graph, FixedKind::Root);
        let threat = fixed(&graph, FixedKind::Threat);
        let choose = fixed(&graph, FixedKind::Choose);
        graph.push_edge(root, threat, 100);
        graph.push_edge(root, choose, 100);
        graph.push_edge(threat, a, 100);
        assert_eq!(find_loose(&graph), vec![b]);
    }
}
