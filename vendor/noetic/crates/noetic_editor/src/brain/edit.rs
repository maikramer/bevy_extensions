//! MOD-031 Editing the brain graph: drag from an output port to an input port to
//! connect two blocks, drag a connected input away to disconnect it, click a block to
//! select it and press Delete to remove it. Each edit can be undone, and compiles the
//! graph into the species at once, so the animals of the World run it.
use bevy::input_focus::InputFocus;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::ui::UiGlobalTransform;
use bevy::window::PrimaryWindow;

use super::BrainGraphs;
use super::camera::GraphView;
use super::compile::compile_graph;
use noetic::noetic_core::model::Reaction;

use super::model::{BrainGraph, NodeId, NodeKind, WHOLE};
use super::rules::{ConnectError, validate_connection};
use super::view::{
    BrainCanvas, GraphBlock, GraphContent, NODE_H_PX, NODE_W_PX, Port, PortSide, block_words,
    connection,
};
use crate::app::Area;
use crate::i18n::tr;
use crate::project::{Command, EditorCommand, Project};
use crate::shell::ToastRequest;
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// How far the pointer may move between press and release for a click, in pixels.
const CLICK_SLOP_PX: f32 = 4.0;
/// The share every branch weight adds up to.
const ALL_PERCENT: u32 = 100;
/// The most random variation Choose adds to the scores (SCR-03-08).
const NOISE_MAX: f32 = 0.4;
/// The highest fear threshold (SCR-03-02).
const FEAR_MAX: f32 = 100.0;

// ==== Plugin =================================================================

/// Runs the edits of the graph while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<GraphPress>().add_systems(
        Update,
        (wire_with_drag, preview_wire, delete_on_key)
            .chain()
            .run_if(in_state(Area::Brain)),
    );
}

// ==== Components =============================================================

/// The connection drawn from a port to the pointer while it is dragged.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct WirePreview;

// ==== Resources ==============================================================

/// What the pointer pressed on the canvas: where, on which block, and the block a
/// connection is being dragged from.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
struct GraphPress {
    at: Option<Vec2>,
    block: Option<NodeId>,
    wire_from: Option<NodeId>,
}

// ==== Commands ===============================================================

/// What an edit of the graph does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum GraphOp {
    /// API-BRN-003 Connects two blocks.
    Connect { from: NodeId, to: NodeId },
    /// API-BRN-004 Removes the connection between two blocks.
    Disconnect { from: NodeId, to: NodeId },
    /// API-BRN-009 Removes a block and its connections.
    Delete(NodeId),
    /// API-BRN-007 Sets the chance of the connection at `index` of `from`.
    SetWeight { from: NodeId, index: usize, pct: u8 },
    /// API-BRN-010 Changes what a reaction block does, keeping its connections.
    SetReaction { node: NodeId, reaction: Reaction },
    /// API-BRN-012 Sets the random variation of Choose.
    SetNoise(f32),
    /// API-BRN-008 Adds a block of `kind` that `from` leads to, at the end of the
    /// column right of `from`.
    Add { kind: NodeKind, from: NodeId },
}

/// An undoable edit of one species' graph: the graph before it, kept by `apply` for
/// `undo`, and the words of its toast.
struct GraphEdit {
    species: String,
    op: GraphOp,
    before: BrainGraph,
    words: Option<String>,
}

impl Command for GraphEdit {
    fn apply(&mut self, world: &mut World) {
        let Some(graph) = world
            .resource::<BrainGraphs>()
            .by_species
            .get(&self.species)
            .cloned()
        else {
            return;
        };
        let mut after = graph.clone();
        self.words = match self.op.clone() {
            GraphOp::Connect { from, to } => {
                connect(&mut after, from, to);
                weights_words(&after, from)
            }
            GraphOp::Disconnect { from, to } => {
                disconnect(&mut after, from, to);
                None
            }
            GraphOp::Delete(id) => {
                let species = world.resource::<Project>().species.get(&self.species);
                let named = graph
                    .nodes
                    .get(&id)
                    .map(|node| block_words(&node.kind, &self.species, species));
                delete_node(&mut after, id);
                named.map(|name| tr("MSG-009").replace("{item}", &name))
            }
            GraphOp::SetWeight { from, index, pct } => {
                set_branch_weight(&mut after, from, index, pct);
                weights_words(&after, from)
            }
            GraphOp::SetReaction { node, reaction } => {
                set_reaction(&mut after, node, reaction);
                None
            }
            GraphOp::SetNoise(noise) => {
                set_noise(&mut after, noise);
                None
            }
            GraphOp::Add { kind, from } => {
                let at = after.next_slot(from);
                let to = after.add_node(kind, at);
                connect(&mut after, from, to);
                Some(tr("MSG-006").to_string())
            }
        };
        self.before = graph;
        set_graph(world, &self.species, after);
    }

    fn undo(&mut self, world: &mut World) {
        set_graph(world, &self.species, self.before.clone());
    }

    fn toast(&self) -> Option<String> {
        self.words.clone()
    }
}

/// An undoable change of a species' fear threshold (API-BRN-011): the same value as
/// Species › Mind, so it lives in the species, not in its graph.
struct FearThresholdEdit {
    species: String,
    value: f32,
    before: f32,
}

impl Command for FearThresholdEdit {
    fn apply(&mut self, world: &mut World) {
        let before = world
            .resource::<Project>()
            .species
            .get(&self.species)
            .map(|species| species.needs.fear_threshold);
        if let Some(before) = before {
            self.before = before;
            set_fear_threshold(world, &self.species, self.value.clamp(0.0, FEAR_MAX));
        }
    }

    fn undo(&mut self, world: &mut World) {
        set_fear_threshold(world, &self.species, self.before);
    }
}

/// The history change that sets the fear threshold of `species` to `value`.
pub(super) fn fear_threshold_edit(species: &str, value: f32) -> EditorCommand {
    EditorCommand::Do(Box::new(FearThresholdEdit {
        species: species.to_string(),
        value,
        before: 0.0,
    }))
}

/// The history change that makes `op` on the graph of `species`.
pub(super) fn graph_edit(species: &str, op: GraphOp) -> EditorCommand {
    EditorCommand::Do(Box::new(GraphEdit {
        species: species.to_string(),
        op,
        before: BrainGraph::default(),
        words: None,
    }))
}

// ==== Systems ================================================================

/// API-BRN-025 Connects, disconnects and selects with the pointer: a press on an
/// output port starts a connection, a press on a connected input port takes its last
/// connection off and keeps dragging it, a release on an input port connects there
/// or says why it cannot, and a click on a block selects it, on the background
/// clears the selection.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn wire_with_drag(
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<&Hovered, With<BrainCanvas>>,
    blocks: Query<(&GraphBlock, &Hovered)>,
    ports: Query<(&Port, &Hovered)>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut view: ResMut<GraphView>,
    mut press: ResMut<GraphPress>,
    mut history: MessageWriter<EditorCommand>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    let Some(name) = view.species.clone() else {
        return;
    };
    let Some(graph) = graphs.by_species.get(&name) else {
        return;
    };
    let cursor = window.cursor_position();
    let port = ports
        .iter()
        .find(|(_, hovered)| hovered.0)
        .map(|(port, _)| *port);
    if mouse.just_pressed(MouseButton::Left) && canvas.0 {
        press.at = cursor;
        press.block = blocks
            .iter()
            .find(|(_, hovered)| hovered.0)
            .map(|(GraphBlock(id), _)| *id);
        press.wire_from = match port {
            Some(Port {
                node,
                side: PortSide::Out,
            }) => Some(node),
            Some(Port {
                node,
                side: PortSide::In,
            }) => {
                let last = graph.edges.iter().rev().find(|edge| edge.to == node);
                last.map(|edge| {
                    history.write(graph_edit(
                        &name,
                        GraphOp::Disconnect {
                            from: edge.from,
                            to: node,
                        },
                    ));
                    edge.from
                })
            }
            None => None,
        };
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    let pressed = std::mem::take(&mut *press);
    if let Some(from) = pressed.wire_from {
        if let Some(Port {
            node: to,
            side: PortSide::In,
        }) = port
        {
            match validate_connection(graph, from, to) {
                Ok(()) => {
                    history.write(graph_edit(&name, GraphOp::Connect { from, to }));
                }
                Err(error) => {
                    let species = project.species.get(&name);
                    toasts.write(ToastRequest {
                        words: refusal_words(error, graph, &name, species),
                        undo: None,
                    });
                }
            }
        }
    } else if pressed
        .at
        .zip(cursor)
        .is_some_and(|(at, now)| at.distance(now) <= CLICK_SLOP_PX)
        && view.selected != pressed.block
    {
        view.selected = pressed.block;
    }
}

/// Draws the connection being dragged, from its port to the pointer.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn preview_wire(
    mut commands: Commands,
    press: Res<GraphPress>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<(&ComputedNode, &UiGlobalTransform), With<BrainCanvas>>,
    content: Single<Entity, With<GraphContent>>,
    graphs: Res<BrainGraphs>,
    view: Res<GraphView>,
    drawn: Query<Entity, With<WirePreview>>,
) {
    for wire in &drawn {
        commands.entity(wire).despawn();
    }
    let (node, transform) = *canvas;
    let from = press.wire_from.and_then(|from| {
        let graph = graphs.by_species.get(view.species.as_deref()?)?;
        graph.nodes.get(&from)
    });
    let (Some(from), Some(cursor)) = (from, window.cursor_position()) else {
        return;
    };
    // the UI places a node by its centre, in physical pixels
    let corner = (transform.translation - node.size() / 2.0) * node.inverse_scale_factor();
    let end = (cursor - corner - view.pan) / view.zoom;
    let start = from.pos + Vec2::new(NODE_W_PX, NODE_H_PX / 2.0);
    commands
        .spawn_scene(connection(start, end))
        .insert((WirePreview, ChildOf(*content)));
}

/// API-BRN-009 Delete removes the selected block; a fixed block stays, and says so.
/// Nothing happens while a text field is being typed in.
fn delete_on_key(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    text_fields: Query<(), With<EditableText>>,
    graphs: Res<BrainGraphs>,
    mut view: ResMut<GraphView>,
    mut history: MessageWriter<EditorCommand>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    let typing = focus
        .get()
        .is_some_and(|entity| text_fields.contains(entity));
    if typing || !keys.just_pressed(KeyCode::Delete) {
        return;
    }
    let (Some(name), Some(id)) = (view.species.clone(), view.selected) else {
        return;
    };
    let Some(node) = graphs
        .by_species
        .get(&name)
        .and_then(|graph| graph.nodes.get(&id))
    else {
        return;
    };
    if is_fixed(&node.kind) {
        toasts.write(ToastRequest {
            words: tr("MSG-004").to_string(),
            undo: None,
        });
        return;
    }
    history.write(graph_edit(&name, GraphOp::Delete(id)));
    view.selected = None;
}

// ==== Helpers ================================================================

/// Keeps `graph` as the graph of `species` and compiles it into the species, in the
/// project and in the running simulation alike. A graph that does not compile
/// leaves the species as it was, with the reason in the log.
fn set_graph(world: &mut World, species: &str, graph: BrainGraph) {
    match compile_graph(&graph) {
        Ok(brain) => {
            if let Some(found) = world.resource_mut::<Project>().species.get_mut(species) {
                found.brain = brain.clone();
            }
            if let Some(found) = world
                .resource_mut::<SimHost>()
                .world
                .species
                .get_mut(species)
            {
                found.brain = brain;
            }
        }
        Err(error) => error!("the brain of {species} does not compile: {error}"),
    }
    world
        .resource_mut::<BrainGraphs>()
        .by_species
        .insert(species.to_string(), graph);
}

/// Writes the fear threshold of `species`, in the project and in the running
/// simulation alike.
fn set_fear_threshold(world: &mut World, species: &str, value: f32) {
    if let Some(found) = world.resource_mut::<Project>().species.get_mut(species) {
        found.needs.fear_threshold = value;
    }
    if let Some(found) = world
        .resource_mut::<SimHost>()
        .world
        .species
        .get_mut(species)
    {
        found.needs.fear_threshold = value;
    }
}

/// API-BRN-007 Sets the connection at `index` of `from` to `pct` (ALG-07): the
/// others share what is left in proportion to their old chances, equally if they
/// had none, so the whole stays 100. A block with a single branch keeps it at 100.
pub(super) fn set_branch_weight(graph: &mut BrainGraph, from: NodeId, index: usize, pct: u8) {
    let old: Vec<u8> = graph.out_edges(from).map(|edge| edge.weight).collect();
    if old.len() < 2 || index >= old.len() {
        return;
    }
    let pct = u32::from(pct).min(ALL_PERCENT);
    let others: Vec<u8> = old
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != index)
        .map(|(_, &weight)| weight)
        .collect();
    let mut weights = share_out(&others, ALL_PERCENT - pct);
    // pct is at most 100, so it fits a u8
    weights.insert(index, pct as u8);
    set_weights(graph, from, &weights);
}

/// API-BRN-010 Makes the reaction block `node` do `reaction`, keeping its id and
/// its connections.
fn set_reaction(graph: &mut BrainGraph, node: NodeId, reaction: Reaction) {
    if let Some(found) = graph.nodes.get_mut(&node)
        && let NodeKind::Reaction { reaction: old, .. } = &mut found.kind
    {
        *old = reaction;
    }
}

/// API-BRN-012 Sets the random variation of Choose, from 0 to `NOISE_MAX`.
fn set_noise(graph: &mut BrainGraph, noise: f32) {
    for node in graph.nodes.values_mut() {
        if let NodeKind::Choose { noise: old } = &mut node.kind {
            *old = noise.clamp(0.0, NOISE_MAX);
        }
    }
}

/// API-BRN-003 Connects `from` to `to`. A block that branches by chance splits the
/// chance equally over its connections; any other connection is always followed.
fn connect(graph: &mut BrainGraph, from: NodeId, to: NodeId) {
    graph.push_edge(from, to, WHOLE);
    if branches_by_chance(graph, from) {
        let count = graph.out_edges(from).count();
        set_weights(graph, from, &share_100(&vec![1; count]));
    }
}

/// API-BRN-004 Removes the connections from `from` to `to`; the other branches of
/// `from` share the chance it had, each in proportion to its own.
fn disconnect(graph: &mut BrainGraph, from: NodeId, to: NodeId) {
    graph
        .edges
        .retain(|edge| !(edge.from == from && edge.to == to));
    rebalance(graph, from);
}

/// API-BRN-009 Removes the block `id` and its connections; every block that led to
/// it shares out the chance it had. A fixed block stays.
fn delete_node(graph: &mut BrainGraph, id: NodeId) {
    if graph.nodes.get(&id).is_none_or(|node| is_fixed(&node.kind)) {
        return;
    }
    let sources: Vec<NodeId> = graph
        .edges
        .iter()
        .filter(|edge| edge.to == id)
        .map(|edge| edge.from)
        .collect();
    graph.nodes.remove(&id);
    graph.edges.retain(|edge| edge.from != id && edge.to != id);
    for source in sources {
        rebalance(graph, source);
    }
}

/// Makes the branches of `from` sum to 100 again, each keeping its share, if `from`
/// branches by chance.
fn rebalance(graph: &mut BrainGraph, from: NodeId) {
    if branches_by_chance(graph, from) {
        let old: Vec<u8> = graph.out_edges(from).map(|edge| edge.weight).collect();
        set_weights(graph, from, &share_100(&old));
    }
}

/// Gives the connections of `from`, in order, the `weights`.
fn set_weights(graph: &mut BrainGraph, from: NodeId, weights: &[u8]) {
    let edges = graph.edges.iter_mut().filter(|edge| edge.from == from);
    for (edge, &weight) in edges.zip(weights) {
        edge.weight = weight;
    }
}

/// Whether the block `id` of `graph` branches by chance.
fn branches_by_chance(graph: &BrainGraph, id: NodeId) -> bool {
    graph
        .nodes
        .get(&id)
        .is_some_and(|node| node.kind.branches_by_chance())
}

/// Whether a block of `kind` is fixed: Root, Threat and Choose cannot be removed.
fn is_fixed(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Root | NodeKind::Threat | NodeKind::Choose { .. }
    )
}

/// `weights` scaled to whole percents that sum to 100 (ALG-07).
fn share_100(weights: &[u8]) -> Vec<u8> {
    share_out(weights, ALL_PERCENT)
}

/// `weights` scaled to whole numbers that sum to `whole`, each as close to its share
/// as whole numbers allow: what rounding down leaves over goes to the largest
/// remainders, the first of equal ones winning (ALG-07). All zero shares equally.
fn share_out(weights: &[u8], whole: u32) -> Vec<u8> {
    let total: u32 = weights.iter().map(|&w| u32::from(w)).sum();
    let weights: Vec<u32> = if total == 0 {
        vec![1; weights.len()]
    } else {
        weights.iter().map(|&w| u32::from(w)).collect()
    };
    let total: u32 = weights.iter().sum();
    if total == 0 {
        return Vec::new();
    }
    let mut shares: Vec<u32> = weights.iter().map(|w| w * whole / total).collect();
    let mut by_remainder: Vec<usize> = (0..weights.len()).collect();
    // a stable sort keeps the first of equal remainders first
    by_remainder
        .sort_by_key(|&i| std::cmp::Reverse(weights.get(i).map_or(0, |w| w * whole % total)));
    let left = whole.saturating_sub(shares.iter().sum::<u32>());
    for &i in by_remainder.iter().take(left as usize) {
        if let Some(share) = shares.get_mut(i) {
            *share += 1;
        }
    }
    // every share is at most 100, so it fits a u8
    shares
        .into_iter()
        .map(|share| share.min(ALL_PERCENT) as u8)
        .collect()
}

/// MSG-008 The chances of the branches of `from`, if it branches by chance into two
/// or more.
fn weights_words(graph: &BrainGraph, from: NodeId) -> Option<String> {
    let weights: Vec<String> = graph
        .out_edges(from)
        .map(|edge| format!("{} %", edge.weight))
        .collect();
    (branches_by_chance(graph, from) && weights.len() > 1)
        .then(|| tr("MSG-008").replace("{item}", &weights.join(" / ")))
}

/// MSG-001, MSG-023, MSG-024 Why a connection was refused, in words.
fn refusal_words(
    error: ConnectError,
    graph: &BrainGraph,
    name: &str,
    species: Option<&noetic::noetic_core::model::Species>,
) -> String {
    let words_of = |id: NodeId| {
        graph
            .nodes
            .get(&id)
            .map(|node| block_words(&node.kind, name, species))
            .unwrap_or_default()
    };
    match error {
        ConnectError::Kind { from, to } => tr("MSG-023")
            .replace("{from}", &words_of(from))
            .replace("{to}", &words_of(to)),
        ConnectError::Cycle | ConnectError::SelfLoop => tr("MSG-001").to_string(),
        ConnectError::Duplicate => tr("MSG-024").to_string(),
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use noetic::noetic_core::model::Reaction;
    use noetic::noetic_core::rng::Rng;

    use super::*;
    use crate::brain::model::{FixedKind, build_graph};
    use crate::sim_host::world_from;

    /// A graph with its fixed blocks and reactions `a`, `b` and `c`.
    fn graph() -> (BrainGraph, [NodeId; 3]) {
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
        let ids = [reaction("a"), reaction("b"), reaction("c")];
        (graph, ids)
    }

    fn weights(graph: &BrainGraph, from: NodeId) -> Vec<u8> {
        graph.out_edges(from).map(|edge| edge.weight).collect()
    }

    fn fixed(graph: &BrainGraph, kind: FixedKind) -> NodeId {
        graph.fixed(kind).unwrap_or_default()
    }

    // ---- connect ------------------------------------------------------------

    /// UT-127 Connecting a block that branches by chance splits its chance equally,
    /// summing to 100, and a connection of Choose is always followed.
    #[test]
    fn a_new_branch_shares_the_chance_equally() {
        let (mut graph, [a, b, c]) = graph();
        let threat = fixed(&graph, FixedKind::Threat);
        connect(&mut graph, threat, a);
        assert_eq!(weights(&graph, threat), vec![100]);
        connect(&mut graph, threat, b);
        connect(&mut graph, threat, c);
        assert_eq!(weights(&graph, threat), vec![34, 33, 33]);
        let choose = fixed(&graph, FixedKind::Choose);
        let graze = graph.add_node(NodeKind::Activity("graze".to_string()), Vec2::ZERO);
        let rest = graph.add_node(NodeKind::Activity("rest".to_string()), Vec2::ZERO);
        connect(&mut graph, choose, graze);
        connect(&mut graph, choose, rest);
        assert_eq!(weights(&graph, choose), vec![WHOLE, WHOLE]);
    }

    // ---- disconnect ---------------------------------------------------------

    /// UT-128 Taking a branch off shares its chance over the others in proportion to
    /// their own, still summing to 100.
    #[test]
    fn the_branches_left_keep_their_proportions() {
        let (mut graph, [a, b, c]) = graph();
        let threat = fixed(&graph, FixedKind::Threat);
        graph.push_edge(threat, a, 60);
        graph.push_edge(threat, b, 30);
        graph.push_edge(threat, c, 10);
        disconnect(&mut graph, threat, b);
        assert_eq!(weights(&graph, threat), vec![86, 14]);
    }

    // ---- delete_node --------------------------------------------------------

    /// UT-129 Deleting a block takes its connections with it and the blocks that led
    /// to it share out its chance; a fixed block stays.
    #[test]
    fn deleting_a_block_takes_its_connections() {
        let (mut graph, [a, b, c]) = graph();
        let threat = fixed(&graph, FixedKind::Threat);
        graph.push_edge(threat, a, 50);
        graph.push_edge(threat, b, 50);
        graph.push_edge(b, c, 100);
        delete_node(&mut graph, b);
        assert!(!graph.nodes.contains_key(&b));
        assert!(
            graph
                .edges
                .iter()
                .all(|edge| edge.from != b && edge.to != b)
        );
        assert_eq!(weights(&graph, threat), vec![100]);
        let before = graph.clone();
        delete_node(&mut graph, threat);
        assert_eq!(graph, before);
    }

    // ---- set_branch_weight --------------------------------------------------

    /// The weights of `start` after setting the one at `index` to `pct`.
    fn after_setting(start: &[u8], index: usize, pct: u8) -> Vec<u8> {
        let mut graph = BrainGraph::new(0.0);
        let threat = fixed(&graph, FixedKind::Threat);
        for (i, &weight) in start.iter().enumerate() {
            let to = graph.add_node(
                NodeKind::Reaction {
                    id: i.to_string(),
                    reaction: Reaction::Hide,
                },
                Vec2::ZERO,
            );
            graph.push_edge(threat, to, weight);
        }
        set_branch_weight(&mut graph, threat, index, pct);
        weights(&graph, threat)
    }

    /// UT-004 With two branches the other takes what is left.
    #[test]
    fn the_other_branch_takes_the_rest() {
        assert_eq!(after_setting(&[60, 40], 0, 70), vec![70, 30]);
    }

    /// UT-005 With three, the others share the rest in proportion, the largest
    /// remainder taking the percent rounding left over.
    #[test]
    fn the_others_share_the_rest_in_proportion() {
        assert_eq!(after_setting(&[50, 30, 20], 1, 60), vec![29, 60, 11]);
    }

    /// UT-006 Branches that had no chance share the rest equally.
    #[test]
    fn branches_with_no_chance_share_equally() {
        assert_eq!(after_setting(&[0, 0, 100], 2, 40), vec![30, 30, 40]);
    }

    /// UT-007 A single branch stays at 100.
    #[test]
    fn a_single_branch_stays_whole() {
        assert_eq!(after_setting(&[100], 0, 40), vec![100]);
    }

    // ---- set_reaction and set_noise -----------------------------------------

    /// UT-131 A new reaction type keeps the block's id and connections, and the
    /// random variation of Choose stays within 0 and `NOISE_MAX`.
    #[test]
    fn a_reaction_keeps_its_place_and_noise_stays_in_range() {
        let (mut graph, [a, b, _]) = graph();
        graph.push_edge(a, b, 100);
        let edges = graph.edges.clone();
        set_reaction(&mut graph, a, Reaction::TakeOff);
        assert!(matches!(
            graph.nodes.get(&a).map(|node| &node.kind),
            Some(NodeKind::Reaction { id, reaction: Reaction::TakeOff }) if id == "a"
        ));
        assert_eq!(graph.edges, edges);
        set_noise(&mut graph, NOISE_MAX * 2.0);
        let noise = graph.nodes.values().find_map(|node| match node.kind {
            NodeKind::Choose { noise } => Some(noise),
            _ => None,
        });
        assert_eq!(noise, Some(NOISE_MAX));
    }

    // ---- GraphEdit ----------------------------------------------------------

    /// UT-130 An edit of the graph compiles into the species of the project and of
    /// the simulation alike, and undo puts back the graph and both brains.
    #[test]
    fn an_edit_reaches_the_species_and_undo_restores_it() {
        let project = Project::new();
        let Some((name, rabbit)) = project.species.get_key_value("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let name = name.clone();
        let graph = build_graph(rabbit);
        let Some(freeze) = graph.nodes.iter().find_map(|(id, node)| match &node.kind {
            NodeKind::Reaction { id: found, .. } if found == "freeze" => Some(*id),
            _ => None,
        }) else {
            panic!("the rabbit freezes");
        };
        let start_brain = rabbit.brain.clone();
        let mut world = World::new();
        world.insert_resource(SimHost {
            world: world_from(&project),
            running: false,
            speed: 1.0,
            accumulator: 0.0,
            rng: Rng::seed(0),
        });
        world.insert_resource(project);
        world.insert_resource(BrainGraphs {
            by_species: [(name.clone(), graph.clone())].into(),
        });
        let brains = |world: &World| {
            let of = |species: Option<&noetic::noetic_core::model::Species>| {
                species.map(|species| species.brain.clone())
            };
            (
                of(world.resource::<Project>().species.get(&name)),
                of(world.resource::<SimHost>().world.species.get(&name)),
            )
        };
        let mut edit = GraphEdit {
            species: name.clone(),
            op: GraphOp::Delete(freeze),
            before: BrainGraph::default(),
            words: None,
        };
        edit.apply(&mut world);
        let (project_brain, sim_brain) = brains(&world);
        assert_eq!(project_brain, sim_brain);
        assert!(project_brain.is_some_and(|brain| !brain.threat.reactions.contains_key("freeze")));
        assert_eq!(
            edit.toast(),
            Some(tr("MSG-009").replace("{item}", "Freeze · reaction"))
        );
        edit.undo(&mut world);
        assert_eq!(
            brains(&world),
            (Some(start_brain.clone()), Some(start_brain))
        );
        assert_eq!(
            world.resource::<BrainGraphs>().by_species.get(&name),
            Some(&graph)
        );
    }
}
