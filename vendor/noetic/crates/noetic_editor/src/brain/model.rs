//! MOD-033 The editable brain graph (TYP-19): the blocks of a species' brain and the
//! connections between them, laid out in columns, built from its `Brain` and compiled
//! back into one.
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};

use bevy::prelude::*;
use noetic::noetic_core::model::{Reaction, Species, WeightedRef};

// ==== Config =================================================================

/// How far apart the columns and the rows of a laid out graph are, in graph pixels.
const COLUMN_PX: f32 = 220.0;
const ROW_PX: f32 = 90.0;
/// The column of a block no connection reaches: the first after the fixed blocks.
const LOOSE_COLUMN: u32 = 2;
/// The weight of a connection that does not branch by chance: Root to its two
/// blocks, Choose to its activities.
pub(super) const WHOLE: u8 = 100;

// ==== Types ==================================================================

/// Names one block of a graph; it never changes while the block lives, and a removed
/// block's id is never given again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct NodeId(pub u32);

/// What a block is. Root, Threat and Choose are fixed: every graph has them once.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NodeKind {
    /// Where thinking starts.
    Root,
    /// Fear past the threshold: the reactions it leads to.
    Threat,
    /// All is calm: the activities whose scores it weighs, with its noise (0–0.4).
    Choose { noise: f32 },
    /// A reaction, by its id in the species.
    Reaction { id: String, reaction: Reaction },
    /// An activity of the library, by name.
    Activity(String),
}

impl NodeKind {
    /// Whether the block picks one of its connections by chance, so their weights sum
    /// to 100: Threat and the reactions do, Root and Choose follow every connection.
    pub(crate) fn branches_by_chance(&self) -> bool {
        matches!(self, NodeKind::Threat | NodeKind::Reaction { .. })
    }
}

/// A block: what it is and where it sits, in graph pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphNode {
    pub kind: NodeKind,
    pub pos: Vec2,
}

/// A connection from one block to the next, with its chance (0–100) where the block
/// it leaves branches by chance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub weight: u8,
}

/// TYP-19 The editable brain of one species. Blocks are kept by id, so iterating them
/// is in a fixed order; connections in the order they were made, which is the order
/// the compiled brain lists them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct BrainGraph {
    pub nodes: BTreeMap<NodeId, GraphNode>,
    pub edges: Vec<Edge>,
    next_id: u32,
}

impl BrainGraph {
    /// A graph with only its fixed blocks, Root, Threat and Choose, unconnected.
    pub(crate) fn new(noise: f32) -> Self {
        let mut graph = BrainGraph::default();
        graph.add_node(NodeKind::Root, Vec2::ZERO);
        graph.add_node(NodeKind::Threat, Vec2::ZERO);
        graph.add_node(NodeKind::Choose { noise }, Vec2::ZERO);
        graph
    }

    /// Adds a block of `kind` at `pos` and gives its id.
    pub(crate) fn add_node(&mut self, kind: NodeKind, pos: Vec2) -> NodeId {
        let id = NodeId(self.next_id);
        self.next_id += 1;
        self.nodes.insert(id, GraphNode { kind, pos });
        id
    }

    /// Connects `from` to `to` with `weight`, with no check: the rules are in
    /// `validate_connection`.
    pub(crate) fn push_edge(&mut self, from: NodeId, to: NodeId, weight: u8) {
        self.edges.push(Edge { from, to, weight });
    }

    /// The fixed block of this kind: Root, Threat or Choose.
    pub(crate) fn fixed(&self, kind: FixedKind) -> Option<NodeId> {
        self.nodes
            .iter()
            .find(|(_, node)| kind.is(&node.kind))
            .map(|(id, _)| *id)
    }

    /// Where a block that `from` leads to goes when it is added: the column right of
    /// `from`, below every block already there.
    pub(crate) fn next_slot(&self, from: NodeId) -> Vec2 {
        let x = self.nodes.get(&from).map_or(0.0, |node| node.pos.x) + COLUMN_PX;
        let lowest = self
            .nodes
            .values()
            .filter(|node| (node.pos.x - x).abs() < COLUMN_PX / 2.0)
            .map(|node| node.pos.y)
            .reduce(f32::max);
        Vec2::new(x, lowest.map_or(0.0, |y| y + ROW_PX))
    }

    /// The connections that leave `from`, in the order they were made.
    pub(crate) fn out_edges(&self, from: NodeId) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |edge| edge.from == from)
    }
}

/// The fixed blocks, to look one up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixedKind {
    Root,
    Threat,
    Choose,
}

impl FixedKind {
    /// Whether `kind` is this fixed block.
    fn is(self, kind: &NodeKind) -> bool {
        matches!(
            (self, kind),
            (FixedKind::Root, NodeKind::Root)
                | (FixedKind::Threat, NodeKind::Threat)
                | (FixedKind::Choose, NodeKind::Choose { .. })
        )
    }
}

// ==== Helpers ================================================================

/// API-BRN-001 The graph of `species`' brain: the fixed blocks, a block per reaction
/// joined as the reactions lead to each other, and a block per activity Choose
/// weighs. Each block sits in the column of its depth from Root, reactions above
/// activities.
pub(crate) fn build_graph(species: &Species) -> BrainGraph {
    let brain = &species.brain;
    let mut graph = BrainGraph::new(brain.choose.noise);
    let (Some(root), Some(threat), Some(choose)) = (
        graph.fixed(FixedKind::Root),
        graph.fixed(FixedKind::Threat),
        graph.fixed(FixedKind::Choose),
    ) else {
        return graph;
    };
    let reactions: BTreeMap<&str, NodeId> = brain
        .threat
        .reactions
        .iter()
        .map(|(id, node)| {
            let kind = NodeKind::Reaction {
                id: id.clone(),
                reaction: node.do_.clone(),
            };
            (id.as_str(), graph.add_node(kind, Vec2::ZERO))
        })
        .collect();
    let activities: Vec<NodeId> = brain
        .choose
        .options
        .iter()
        .map(|name| graph.add_node(NodeKind::Activity(name.clone()), Vec2::ZERO))
        .collect();
    let link = |graph: &mut BrainGraph, from: NodeId, refs: &[WeightedRef]| {
        for (id, weight) in refs {
            if let Some(&to) = reactions.get(id.as_str()) {
                graph.push_edge(from, to, *weight);
            }
        }
    };
    graph.push_edge(root, threat, WHOLE);
    graph.push_edge(root, choose, WHOLE);
    link(&mut graph, threat, &brain.threat.first);
    for (id, node) in &brain.threat.reactions {
        if let Some(&from) = reactions.get(id.as_str()) {
            link(&mut graph, from, &node.next);
        }
    }
    for &activity in &activities {
        graph.push_edge(choose, activity, WHOLE);
    }
    lay_out(&mut graph, root);
    graph
}

/// Places every block in the column of its depth from `root`, in the order the
/// connections reach it; a block no connection reaches goes in `LOOSE_COLUMN`.
fn lay_out(graph: &mut BrainGraph, root: NodeId) {
    let mut depth = BTreeMap::from([(root, 0_u32)]);
    let mut order = vec![root];
    let mut queue = VecDeque::from([root]);
    while let Some(from) = queue.pop_front() {
        let next = depth.get(&from).copied().unwrap_or_default() + 1;
        for to in graph.out_edges(from).map(|edge| edge.to) {
            if let Entry::Vacant(slot) = depth.entry(to) {
                slot.insert(next);
                order.push(to);
                queue.push_back(to);
            }
        }
    }
    let loose: Vec<NodeId> = graph
        .nodes
        .keys()
        .filter(|id| !depth.contains_key(id))
        .copied()
        .collect();
    for id in loose {
        depth.insert(id, LOOSE_COLUMN);
        order.push(id);
    }
    let mut rows: BTreeMap<u32, u32> = BTreeMap::new();
    for id in order {
        let column = depth.get(&id).copied().unwrap_or_default();
        let row = rows.entry(column).or_default();
        if let Some(node) = graph.nodes.get_mut(&id) {
            // a graph has a few dozen blocks, far below where u32 to f32 loses digits
            node.pos = Vec2::new(column as f32 * COLUMN_PX, *row as f32 * ROW_PX);
        }
        *row += 1;
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;

    /// The built-in rabbit.
    fn rabbit() -> Species {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        rabbit.clone()
    }

    /// The block of the reaction `id`.
    fn reaction(graph: &BrainGraph, id: &str) -> Option<NodeId> {
        graph
            .nodes
            .iter()
            .find_map(|(node_id, node)| match &node.kind {
                NodeKind::Reaction { id: found, .. } if found == id => Some(*node_id),
                _ => None,
            })
    }

    // ---- build_graph --------------------------------------------------------

    /// UT-122 The rabbit's graph has its fixed blocks once, a block for every reaction
    /// and every activity, and each reaction sits right of the one leading to it.
    #[test]
    fn every_part_of_the_brain_gets_a_block_in_its_column() {
        let rabbit = rabbit();
        let graph = build_graph(&rabbit);
        for kind in [FixedKind::Root, FixedKind::Threat, FixedKind::Choose] {
            let count = graph.nodes.values().filter(|n| kind.is(&n.kind)).count();
            assert_eq!(count, 1, "{kind:?}");
        }
        let brain = &rabbit.brain;
        let fixed = 3;
        assert_eq!(
            graph.nodes.len(),
            fixed + brain.threat.reactions.len() + brain.choose.options.len()
        );
        let x = |id: Option<NodeId>| {
            id.and_then(|id| graph.nodes.get(&id))
                .map(|node| node.pos.x)
                .unwrap_or(f32::NAN)
        };
        assert!(x(reaction(&graph, "thump")) > x(reaction(&graph, "freeze")));
        assert!(x(reaction(&graph, "freeze")) > x(graph.fixed(FixedKind::Threat)));
    }
}
