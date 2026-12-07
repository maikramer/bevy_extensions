//! MOD-035 The graph view of the Brain area (SCR-02): its toolbar, and the canvas where
//! the blocks of the shown species' brain and the connections between them are drawn.
use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor, ThemeToken};
use bevy::feathers::tokens;
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::model::Species;

use super::BrainGraphs;
use super::camera::{GraphCamAction, GraphView};
use super::live::FollowAnimal;
use super::model::{BrainGraph, NodeId, NodeKind, build_graph};
use super::rules::find_loose;
use super::steps::StepBlock;
use crate::app::{Area, EditorSet};
use crate::i18n::{tr, tr_n};
use crate::project::Project;
use crate::shell::{AreaView, MainView};
use crate::theme::{Tooltip, UiItem, button, readout, tool_button};

// ==== Config =================================================================

/// The size of a block, in graph pixels, and the space inside it.
pub(super) const NODE_W_PX: f32 = 170.0;
pub(super) const NODE_H_PX: f32 = 40.0;
const NODE_PAD_PX: f32 = 8.0;
/// How thick the line around a block and a connection are.
const LINE_PX: f32 = 1.0;
const EDGE_PX: f32 = 2.0;
/// The size of the chance shown on a branching connection.
const CHANCE_W_PX: f32 = 44.0;
const CHANCE_H_PX: f32 = 20.0;
/// The space around and between the tools of the toolbar.
const TOOLBAR_PAD_PX: f32 = 6.0;
const TOOLBAR_GAP_PX: f32 = 4.0;
/// The size of a connection port, on the middle of a block's side.
const PORT_PX: f32 = 12.0;
/// How far apart the blocks of a step chain are, in graph pixels.
const STEP_GAP_PX: f32 = 220.0;
/// How many connections a block that branches by chance needs before their chances
/// show (SCR-02-23).
const BRANCHES_TO_SHOW_CHANCE: usize = 2;

// ==== Plugin =================================================================

/// Shows the Brain view and draws the graph of the species it shows.
pub(super) fn plugin(app: &mut App) {
    // the first OnEnter runs before Startup, when there is no main view to fill yet
    app.add_systems(OnEnter(Area::Brain), spawn_brain_view)
        .add_systems(PostStartup, spawn_brain_view)
        .add_systems(
            Update,
            (render_graph, show_status, show_back)
                .in_set(EditorSet::Views)
                .run_if(in_state(Area::Brain)),
        )
        .add_observer(use_toolbar_on_click);
}

// ==== Components =============================================================

/// SCR-02-16 The canvas the graph is drawn on.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct BrainCanvas;

/// The holder of everything drawn on the canvas: the camera pans and zooms it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct GraphContent;

/// A block, connection or chance drawn on the canvas, drawn again when the graph
/// changes.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct GraphItem;

/// The outline a block has when the followed animal is not running it.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub(super) struct BaseBorder(pub ThemeToken);

/// A block drawn on the canvas: the block of the graph it shows.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct GraphBlock(pub NodeId);

/// SCR-02-24, SCR-02-25 A connection port: the block it belongs to, and whether
/// connections leave or arrive there.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Port {
    pub node: NodeId,
    pub side: PortSide,
}

/// The side of a block a port is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PortSide {
    /// Where connections arrive, on the left.
    #[default]
    In,
    /// Where connections leave, on the right.
    Out,
}

/// SCR-02-10 The status of the graph: a check, or how many blocks are loose.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct GraphStatus;

/// A button of the Brain toolbar that is not the camera's.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ToolbarAction {
    /// SCR-02-15 Goes to the World to test the species.
    #[default]
    TestInWorld,
    /// SCR-04-01 Goes back from an activity's steps to the brain.
    Back,
}

// ==== Systems ================================================================

/// API-APP-001 step 3 Spawns the Brain view in the main view, showing the graph of
/// the species shown before, or of the first species, built the first time.
fn spawn_brain_view(
    mut commands: Commands,
    main: Single<Entity, With<MainView>>,
    project: Res<Project>,
    mut graphs: ResMut<BrainGraphs>,
    mut view: ResMut<GraphView>,
) {
    let shown = view
        .species
        .clone()
        .filter(|name| project.species.contains_key(name))
        .or_else(|| project.species.keys().next().cloned());
    if let Some(name) = &shown
        && !graphs.by_species.contains_key(name)
        && let Some(species) = project.species.get(name)
    {
        graphs.by_species.insert(name.clone(), build_graph(species));
    }
    if view.species != shown {
        view.species = shown;
    }
    commands.spawn_scene(brain_area()).insert((
        AreaView(Area::Brain),
        DespawnOnExit(Area::Brain),
        ChildOf(*main),
    ));
}

/// API-BRN-021 Draws the graph shown when it changes, when another species or block
/// is selected, or when the view opens: its connections, the chance of each branch
/// of Threat and the reactions (Root and Choose do not branch by chance), then its
/// blocks over them with their ports. Panning and zooming move the drawing, never
/// draw it again.
fn render_graph(
    mut commands: Commands,
    graphs: Res<BrainGraphs>,
    view: Res<GraphView>,
    project: Res<Project>,
    content: Single<(Entity, Ref<GraphContent>)>,
    items: Query<Entity, With<GraphItem>>,
    mut drawn: Local<(
        Option<String>,
        Option<NodeId>,
        Option<String>,
        Option<usize>,
    )>,
) {
    let (content, holder) = *content;
    let shown = (
        view.species.clone(),
        view.selected,
        view.open_activity.clone(),
        view.selected_step,
    );
    // the project changes the words of a block, such as the fear threshold of Threat
    let changed = graphs.is_changed() || project.is_changed() || holder.is_added();
    if !changed && *drawn == shown {
        return;
    }
    *drawn = shown;
    // ponytail: the whole graph is drawn again on every change, fine for a few dozen
    // blocks; update the changed entities in place if graphs grow large
    for item in &items {
        commands.entity(item).despawn();
    }
    let Some(name) = view.species.as_deref() else {
        return;
    };
    let species = project.species.get(name);
    if let Some(open) = &view.open_activity {
        let steps = species
            .and_then(|species| species.activities.get(open))
            .map(|activity| activity.steps.clone())
            .unwrap_or_default();
        draw_steps(&mut commands, content, &steps, view.selected_step);
        return;
    }
    let Some(graph) = graphs.by_species.get(name) else {
        return;
    };
    for edge in &graph.edges {
        let (Some(from), Some(to)) = (graph.nodes.get(&edge.from), graph.nodes.get(&edge.to))
        else {
            continue;
        };
        let start = from.pos + Vec2::new(NODE_W_PX, NODE_H_PX / 2.0);
        let end = to.pos + Vec2::new(0.0, NODE_H_PX / 2.0);
        commands
            .spawn_scene(connection(start, end))
            .insert(ChildOf(content));
        if from.kind.branches_by_chance()
            && graph.out_edges(edge.from).count() >= BRANCHES_TO_SHOW_CHANCE
        {
            commands
                .spawn_scene(chance(start.midpoint(end), edge.weight))
                .insert(ChildOf(content));
        }
    }
    for (&id, node) in &graph.nodes {
        let look = block_look(&node.kind, name, species);
        let border = if view.selected == Some(id) {
            tokens::FOCUS_RING
        } else {
            look.border
        };
        let drawn = commands
            .spawn_scene(block(look.item, look.words, border.clone(), node.pos))
            .insert((
                Name::new(look.object),
                GraphBlock(id),
                BaseBorder(border),
                ChildOf(content),
            ))
            .id();
        let (takes_in, gives_out) = ports_of(&node.kind);
        for (side, has) in [(PortSide::In, takes_in), (PortSide::Out, gives_out)] {
            if has {
                commands
                    .spawn_scene(port(side))
                    .insert((Port { node: id, side }, ChildOf(drawn)));
            }
        }
    }
}

/// API-BRN-023 Shows whether every block of the graph is connected, or how many are
/// loose.
fn show_status(
    graphs: Res<BrainGraphs>,
    view: Res<GraphView>,
    mut status: Single<&mut Text, With<GraphStatus>>,
) {
    let loose = view
        .species
        .as_deref()
        .and_then(|name| graphs.by_species.get(name))
        .map_or(0, |graph: &BrainGraph| find_loose(graph).len());
    let words = if loose == 0 {
        tr("SCR-02-10.ok").to_string()
    } else {
        tr_n("SCR-02-10.loose", loose)
    };
    if status.0 != words {
        status.0 = words;
    }
}

/// Shows the Back button only while an activity's steps are shown.
fn show_back(view: Res<GraphView>, mut buttons: Query<(&ToolbarAction, &mut Node)>) {
    let display = if view.open_activity.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    for (action, mut node) in &mut buttons {
        if *action == ToolbarAction::Back && node.display != display {
            node.display = display;
        }
    }
}

/// API-APP-001, API-BRN-015 A toolbar button was clicked: the editor goes to the
/// World area, or back from an activity's steps to the brain.
fn use_toolbar_on_click(
    activate: On<Activate>,
    buttons: Query<&ToolbarAction>,
    mut next: ResMut<NextState<Area>>,
    mut view: ResMut<GraphView>,
) {
    match buttons.get(activate.entity) {
        Ok(ToolbarAction::TestInWorld) => next.set(Area::World),
        Ok(ToolbarAction::Back) => {
            view.open_activity = None;
            view.selected_step = None;
            view.fitted = false;
        }
        Err(_) => {}
    }
}

/// API-BRN-021 Draws the steps of an activity: Start, then each step in order, one
/// connection between each two.
fn draw_steps(
    commands: &mut Commands,
    content: Entity,
    steps: &[noetic::noetic_core::model::Step],
    selected: Option<usize>,
) {
    commands
        .spawn_scene(block(
            "SCR-04-03",
            tr("SCR-04-03.label").to_string(),
            tokens::GROUP_BORDER,
            step_pos(0),
        ))
        .insert((Name::new("nodStart"), ChildOf(content)));
    for (index, step) in steps.iter().enumerate() {
        let at = step_pos(index + 1);
        let from = step_pos(index) + Vec2::new(NODE_W_PX, NODE_H_PX / 2.0);
        commands
            .spawn_scene(connection(from, at + Vec2::new(0.0, NODE_H_PX / 2.0)))
            .insert(ChildOf(content));
        let words = tr("SCR-04-04.label")
            .replace("{item}", &format!("{:?}", step.do_))
            .replace("{least}", &format!("{:.1}", step.secs.0))
            .replace("{most}", &format!("{:.1}", step.secs.1));
        let border = if selected == Some(index) {
            tokens::FOCUS_RING
        } else {
            tokens::GROUP_BORDER
        };
        commands
            .spawn_scene(block("SCR-04-04", words, border.clone(), at))
            .insert((
                Name::new("nodStep"),
                StepBlock(index),
                BaseBorder(border),
                ChildOf(content),
            ));
    }
}

/// Where the block at `index` of a step chain sits, Start being 0, in graph pixels.
pub(super) fn step_pos(index: usize) -> Vec2 {
    // a chain of a few dozen steps, far below where usize to f32 loses digits
    Vec2::new(index as f32 * STEP_GAP_PX, 0.0)
}

// ==== Helpers ================================================================

/// How a block looks: its External Design item and object name, its words, and the
/// colour of its line, which marks the blocks of danger.
#[derive(Debug, Clone, PartialEq)]
struct BlockLook {
    item: &'static str,
    object: &'static str,
    words: String,
    border: ThemeToken,
}

/// How the block of `kind` looks in the brain of the species `name`.
fn block_look(kind: &NodeKind, name: &str, species: Option<&Species>) -> BlockLook {
    let look = |item, object, words, border| BlockLook {
        item,
        object,
        words,
        border,
    };
    let plain = tokens::GROUP_BORDER;
    let danger = tokens::TEXT_INPUT_X_AXIS;
    match kind {
        NodeKind::Root => {
            let words = tr("SCR-02-17.label").replace("{item}", &capitalized(name));
            look("SCR-02-17", "nodRoot", words, plain)
        }
        NodeKind::Threat => {
            let threshold = species.map_or(0.0, |species| species.needs.fear_threshold);
            // a threshold is 0 to 100, so it rounds to a small whole number
            let words = tr_n("SCR-02-18.label", threshold.round().max(0.0) as usize);
            look("SCR-02-18", "nodThreat", words, danger)
        }
        NodeKind::Choose { .. } => look(
            "SCR-02-19",
            "nodChoose",
            tr("SCR-02-19.label").to_string(),
            plain,
        ),
        NodeKind::Reaction { id, .. } => {
            let words = tr("SCR-02-20.label").replace("{item}", &capitalized(id));
            look("SCR-02-20", "nodReaction", words, danger)
        }
        NodeKind::Activity(activity) => {
            let words = match species.and_then(|species| species.activities.get(activity)) {
                Some(found) => {
                    let key = if found.steps.len() == 1 {
                        "SCR-02-21.one"
                    } else {
                        "SCR-02-21.label"
                    };
                    tr_n(key, found.steps.len())
                        .replace("{item}", &capitalized(activity))
                        .replace("{need}", &format!("{:?}", found.need))
                }
                None => capitalized(activity),
            };
            look("SCR-02-21", "nodActivity", words, plain)
        }
    }
}

/// What the block of `kind` says in the brain of the species `name`, for a message
/// that names it.
pub(super) fn block_words(kind: &NodeKind, name: &str, species: Option<&Species>) -> String {
    block_look(kind, name, species).words
}

/// Which ports the block of `kind` has: an input where something leads to it, an
/// output where it leads on.
fn ports_of(kind: &NodeKind) -> (bool, bool) {
    match kind {
        NodeKind::Root => (false, true),
        NodeKind::Threat | NodeKind::Choose { .. } | NodeKind::Reaction { .. } => (true, true),
        NodeKind::Activity(_) => (true, false),
    }
}

/// `word` with its first letter in capitals: "freeze" reads "Freeze".
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The line of a connection from `start` to `end`: the top left corner of the
/// unrotated bar, its length, and the angle it turns by, clockwise on screen.
fn connection_line(start: Vec2, end: Vec2) -> (Vec2, f32, f32) {
    let along = end - start;
    let length = along.length();
    let corner = start.midpoint(end) - Vec2::new(length, EDGE_PX) / 2.0;
    (corner, length, along.y.atan2(along.x))
}

// ---- scenes -----------------------------------------------------------------

/// The Brain view: the toolbar, then the canvas the graph is drawn on.
fn brain_area() -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
        }
        Children [
            Node {
                padding: UiRect::all(px(TOOLBAR_PAD_PX)),
                column_gap: px(TOOLBAR_GAP_PX),
                align_items: AlignItems::Center,
            }
            ThemeBackgroundColor(tokens::PANE_HEADER_BG)
            Children [
                @readout()
                #icnGraphStatus
                UiItem("SCR-02-10")
                Tooltip
                Hovered
                GraphStatus
                --
                Node { flex_grow: 1.0 }
                --
                @button("SCR-02-11.label", false)
                #selFollowAnimal
                UiItem("SCR-02-11")
                Tooltip
                FollowAnimal
                --
                @tool_button("SCR-04-01.label")
                #btnBack
                UiItem("SCR-04-01")
                Tooltip
                ToolbarAction::Back
                Node { display: Display::None }
                --
                @tool_button("SCR-02-12.label")
                #btnZoomOut
                UiItem("SCR-02-12")
                Tooltip
                GraphCamAction::ZoomOut
                --
                @tool_button("SCR-02-13.label")
                #btnZoomIn
                UiItem("SCR-02-13")
                Tooltip
                GraphCamAction::ZoomIn
                --
                @tool_button("SCR-02-14.label")
                #btnFitGraph
                UiItem("SCR-02-14")
                Tooltip
                GraphCamAction::Fit
                --
                @button("SCR-02-15.label", false)
                #btnTestInWorld
                UiItem("SCR-02-15")
                Tooltip
                ToolbarAction::TestInWorld
            ]
            --
            #cnvGraph
            UiItem("SCR-02-16")
            BrainCanvas
            Hovered
            Node {
                flex_grow: 1.0,
                overflow: Overflow::clip(),
            }
            ThemeBackgroundColor(tokens::WINDOW_BG)
            Children [
                GraphContent
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: px(0),
                    height: px(0),
                }
            ]
        ]
    }
}

/// A block saying `words` at `at`, in graph pixels.
fn block(item: &'static str, words: String, border: ThemeToken, at: Vec2) -> impl Scene {
    bsn! {
        GraphItem
        UiItem(item)
        Tooltip
        Hovered
        Node {
            position_type: PositionType::Absolute,
            left: px(at.x),
            top: px(at.y),
            width: px(NODE_W_PX),
            height: px(NODE_H_PX),
            padding: UiRect::horizontal(px(NODE_PAD_PX)),
            align_items: AlignItems::Center,
            border: UiRect::all(px(LINE_PX)),
        }
        ThemeBackgroundColor(tokens::GROUP_BG)
        ThemeBorderColor(border)
        Children [
            @readout()
            Text(words)
        ]
    }
}

/// The line of a connection from `start` to `end`, a bar turned to point along it.
pub(super) fn connection(start: Vec2, end: Vec2) -> impl Scene {
    let (corner, length, angle) = connection_line(start, end);
    bsn! {
        GraphItem
        Node {
            position_type: PositionType::Absolute,
            left: px(corner.x),
            top: px(corner.y),
            width: px(length),
            height: px(EDGE_PX),
        }
        UiTransform { rotation: Rot2::radians(angle) }
        // a line never takes the pointer from the canvas under it
        Pickable { should_block_lower: false, is_hoverable: false }
        ThemeBackgroundColor(tokens::TEXT_DIM)
    }
}

/// A connection port on the middle of the `side` of its block.
fn port(side: PortSide) -> impl Scene {
    let (left, right) = match side {
        PortSide::In => (px(-PORT_PX / 2.0), Val::Auto),
        PortSide::Out => (Val::Auto, px(-PORT_PX / 2.0)),
    };
    let item = match side {
        PortSide::In => "SCR-02-25",
        PortSide::Out => "SCR-02-24",
    };
    bsn! {
        UiItem(item)
        Tooltip
        Hovered
        Node {
            position_type: PositionType::Absolute,
            left: left,
            right: right,
            top: px((NODE_H_PX - PORT_PX) / 2.0),
            width: px(PORT_PX),
            height: px(PORT_PX),
            border: UiRect::all(px(LINE_PX)),
            border_radius: BorderRadius::MAX,
        }
        ThemeBackgroundColor(tokens::BUTTON_BG)
        ThemeBorderColor(tokens::TEXT_DIM)
    }
}

/// SCR-02-23 The chance of a branch, centred at `at`.
fn chance(at: Vec2, weight: u8) -> impl Scene {
    let words = tr_n("SCR-02-23.label", usize::from(weight));
    let corner = at - Vec2::new(CHANCE_W_PX, CHANCE_H_PX) / 2.0;
    bsn! {
        #lblEdgeChance
        GraphItem
        UiItem("SCR-02-23")
        Tooltip
        Hovered
        Node {
            position_type: PositionType::Absolute,
            left: px(corner.x),
            top: px(corner.y),
            width: px(CHANCE_W_PX),
            height: px(CHANCE_H_PX),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
        }
        ThemeBackgroundColor(tokens::MENU_BG)
        Children [
            @readout()
            Text(words)
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_4;

    use super::*;
    use crate::theme::testing::assert_controls_explained;

    const TOLERANCE: f32 = 1e-4;

    // ---- brain_area ---------------------------------------------------------

    /// UT-034 Every button of the Brain toolbar carries its External Design item and
    /// a tooltip, with its words in the table.
    #[test]
    fn every_brain_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(brain_area());
    }

    // ---- block_look ---------------------------------------------------------

    /// UT-124 Each block of the rabbit says what it is: whose brain starts at Root,
    /// the fear Threat waits for, the reaction, and the activity with its need and
    /// steps; danger blocks are marked.
    #[test]
    fn every_block_says_what_it_is() {
        let project = Project::new();
        let Some((name, rabbit)) = project.species.get_key_value("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let words = |kind: &NodeKind| block_look(kind, name, Some(rabbit)).words;
        assert_eq!(words(&NodeKind::Root), "Rabbit · brain start");
        assert_eq!(words(&NodeKind::Threat), "Threat > 60");
        let freeze = NodeKind::Reaction {
            id: "freeze".to_string(),
            reaction: noetic::noetic_core::model::Reaction::Hide,
        };
        assert_eq!(words(&freeze), "Freeze · reaction");
        let steps = rabbit.activities.get("graze").map_or(0, |a| a.steps.len());
        assert_eq!(
            words(&NodeKind::Activity("graze".to_string())),
            format!("Graze · Hunger · {steps} steps")
        );
        assert_eq!(
            block_look(&NodeKind::Threat, name, Some(rabbit)).border,
            tokens::TEXT_INPUT_X_AXIS
        );
    }

    // ---- connection_line ----------------------------------------------------

    /// UT-125 A connection is a bar as long as the gap, centred between its ends and
    /// turned toward the end, down the screen counting clockwise.
    #[test]
    fn a_connection_spans_its_two_ends() {
        let (corner, length, angle) = connection_line(Vec2::ZERO, Vec2::splat(10.0));
        assert!((length - 200.0_f32.sqrt()).abs() <= TOLERANCE);
        assert!((angle - FRAC_PI_4).abs() <= TOLERANCE);
        let centre = corner + Vec2::new(length, EDGE_PX) / 2.0;
        assert!((centre - Vec2::splat(5.0)).length() <= TOLERANCE);
    }
}
