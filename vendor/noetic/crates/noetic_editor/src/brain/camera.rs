//! The camera over the brain graph (API-BRN-020): the wheel and the toolbar zoom it,
//! dragging the background pans it, and Fit shows every block. The graph is fitted
//! the first time it is shown.
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::ui_widgets::Activate;
use bevy::window::PrimaryWindow;

use super::BrainGraphs;
use super::model::{BrainGraph, NodeId};
use super::steps::StepBlock;
use super::view::{BrainCanvas, GraphBlock, GraphContent, NODE_H_PX, NODE_W_PX, step_pos};
use crate::app::Area;
use crate::project::Project;

// ==== Config =================================================================

/// The closest and the farthest the graph zooms.
const ZOOM_MIN: f32 = 0.3;
const ZOOM_MAX: f32 = 2.5;
/// How much one click of a zoom button, and one notch of the wheel, zoom by.
const ZOOM_STEP: f32 = 1.2;
const WHEEL_STEP: f32 = 1.1;
/// The room left around the blocks when they are fitted, in screen pixels.
const FIT_MARGIN_PX: f32 = 40.0;

// ==== Plugin =================================================================

/// Moves the camera over the graph while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<GraphView>()
        .add_systems(
            Update,
            (
                fit_when_first_shown,
                zoom_with_wheel,
                pan_with_drag,
                place_content,
            )
                .chain()
                .run_if(in_state(Area::Brain)),
        )
        .add_observer(move_graph_on_click);
}

// ==== Components =============================================================

/// A camera button of the Brain toolbar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum GraphCamAction {
    /// SCR-02-12
    #[default]
    ZoomOut,
    /// SCR-02-13
    ZoomIn,
    /// SCR-02-14
    Fit,
}

// ==== Resources ==============================================================

/// RES-09 What the Brain view shows: the species whose graph it is, the block
/// selected, and where the camera is: the screen offset of the graph's origin from
/// the canvas corner, and the zoom. It is kept while other areas are shown.
#[derive(Resource, Debug, Clone, PartialEq)]
pub(crate) struct GraphView {
    pub species: Option<String>,
    pub selected: Option<NodeId>,
    /// The activity whose steps the canvas shows instead of the brain (SCR-04).
    pub open_activity: Option<String>,
    /// The step of the open activity selected, by its place.
    pub selected_step: Option<usize>,
    /// The animal followed live, by its index in the simulation (SCR-02-11).
    pub followed: Option<usize>,
    pub pan: Vec2,
    pub zoom: f32,
    /// Whether the graph has been fitted to the canvas once.
    pub fitted: bool,
}

impl Default for GraphView {
    fn default() -> Self {
        GraphView {
            species: None,
            selected: None,
            open_activity: None,
            selected_step: None,
            followed: None,
            pan: Vec2::splat(FIT_MARGIN_PX),
            zoom: 1.0,
            fitted: false,
        }
    }
}

// ==== Systems ================================================================

/// API-BRN-020 A camera button was clicked: the graph zooms around the middle of the
/// canvas, or fits every block in it.
fn move_graph_on_click(
    activate: On<Activate>,
    actions: Query<&GraphCamAction>,
    canvas: Single<&ComputedNode, With<BrainCanvas>>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut view: ResMut<GraphView>,
) {
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    let size = canvas.size() * canvas.inverse_scale_factor();
    let (pan, zoom) = match action {
        GraphCamAction::ZoomOut => zoom_at(view.pan, view.zoom, ZOOM_STEP.recip(), size / 2.0),
        GraphCamAction::ZoomIn => zoom_at(view.pan, view.zoom, ZOOM_STEP, size / 2.0),
        GraphCamAction::Fit => match shown_bounds(&graphs, &project, &view) {
            Some(bounds) => fit(bounds, size),
            None => return,
        },
    };
    view.pan = pan;
    view.zoom = zoom;
}

/// Fits the graph to the canvas the first time it is shown, once the canvas has a
/// size.
fn fit_when_first_shown(
    canvas: Single<&ComputedNode, With<BrainCanvas>>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut view: ResMut<GraphView>,
) {
    let size = canvas.size() * canvas.inverse_scale_factor();
    if view.fitted || size.min_element() < 1.0 {
        return;
    }
    if let Some(bounds) = shown_bounds(&graphs, &project, &view) {
        (view.pan, view.zoom) = fit(bounds, size);
        view.fitted = true;
    }
}

/// KEY-08 The wheel over the canvas zooms the graph around the pointer.
fn zoom_with_wheel(
    scroll: Res<AccumulatedMouseScroll>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<(&Hovered, &ComputedNode, &UiGlobalTransform), With<BrainCanvas>>,
    mut view: ResMut<GraphView>,
) {
    let (hovered, node, transform) = *canvas;
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    if !hovered.0 || scroll.delta.y == 0.0 {
        return;
    }
    let step = if scroll.delta.y > 0.0 {
        WHEEL_STEP
    } else {
        WHEEL_STEP.recip()
    };
    // the UI places a node by its centre, in physical pixels
    let corner = (transform.translation - node.size() / 2.0) * node.inverse_scale_factor();
    (view.pan, view.zoom) = zoom_at(view.pan, view.zoom, step, cursor - corner);
}

/// KEY-09 Dragging the background of the canvas pans the graph with the pointer; a
/// press on a block or its ports is the edits' to use.
fn pan_with_drag(
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<&Hovered, With<BrainCanvas>>,
    blocks: Query<&Hovered, Or<(With<GraphBlock>, With<StepBlock>)>>,
    mut last: Local<Option<Vec2>>,
    mut view: ResMut<GraphView>,
) {
    let cursor = window.cursor_position();
    let on_block = blocks.iter().any(|hovered| hovered.0);
    if mouse.just_pressed(MouseButton::Left) && canvas.0 && !on_block {
        *last = cursor;
    }
    if !mouse.pressed(MouseButton::Left) {
        *last = None;
        return;
    }
    let (Some(from), Some(to)) = (*last, cursor) else {
        return;
    };
    if from != to {
        view.pan += to - from;
        *last = Some(to);
    }
}

/// Moves and scales the drawing of the graph to where the camera is.
fn place_content(view: Res<GraphView>, mut content: Single<&mut UiTransform, With<GraphContent>>) {
    let placed = UiTransform {
        translation: Val2::px(view.pan.x, view.pan.y),
        scale: Vec2::splat(view.zoom),
        ..default()
    };
    if **content != placed {
        **content = placed;
    }
}

// ==== Helpers ================================================================

/// The bounds of the blocks shown, in graph pixels: the steps of the open activity,
/// or the blocks of the graph.
fn shown_bounds(graphs: &BrainGraphs, project: &Project, view: &GraphView) -> Option<Rect> {
    if let Some(open) = &view.open_activity {
        let species = project.species.get(view.species.as_deref()?)?;
        let last = step_pos(species.activities.get(open)?.steps.len());
        return Some(Rect::from_corners(
            Vec2::ZERO,
            last + Vec2::new(NODE_W_PX, NODE_H_PX),
        ));
    }
    let graph: &BrainGraph = graphs.by_species.get(view.species.as_deref()?)?;
    graph
        .nodes
        .values()
        .map(|node| Rect::from_corners(node.pos, node.pos + Vec2::new(NODE_W_PX, NODE_H_PX)))
        .reduce(|all, block| all.union(block))
}

/// The camera after zooming by `factor` around `at`, a point of the canvas in screen
/// pixels, which stays over the same point of the graph; the zoom stays within its
/// limits.
fn zoom_at(pan: Vec2, zoom: f32, factor: f32, at: Vec2) -> (Vec2, f32) {
    let next = (zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    (at - (at - pan) * (next / zoom), next)
}

/// The camera that shows all of `bounds` (graph pixels) in the middle of a canvas of
/// `size` screen pixels, with `FIT_MARGIN_PX` around them, as large as the limits
/// allow.
fn fit(bounds: Rect, size: Vec2) -> (Vec2, f32) {
    let room = (size - 2.0 * FIT_MARGIN_PX).max(Vec2::ONE);
    let scale = room / bounds.size().max(Vec2::ONE);
    let zoom = scale.min_element().clamp(ZOOM_MIN, ZOOM_MAX);
    (size / 2.0 - bounds.center() * zoom, zoom)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const TOLERANCE: f32 = 1e-3;

    // ---- zoom_at and fit ----------------------------------------------------

    /// UT-126 Zooming keeps the point under the pointer still and stops at its
    /// limits, and fitting puts the middle of the blocks in the middle of the canvas.
    #[test]
    fn zoom_keeps_the_pointer_still_and_fit_centres_the_graph() {
        let at = Vec2::new(100.0, 50.0);
        let pan = Vec2::new(20.0, 10.0);
        let (next_pan, next_zoom) = zoom_at(pan, 1.0, ZOOM_STEP, at);
        // the graph point under the pointer, before and after
        let before = at - pan;
        let after = (at - next_pan) / next_zoom;
        assert!((before - after).length() <= TOLERANCE);
        assert!((zoom_at(pan, ZOOM_MAX, ZOOM_STEP, at).1 - ZOOM_MAX).abs() <= TOLERANCE);
        assert!((zoom_at(pan, ZOOM_MIN, ZOOM_STEP.recip(), at).1 - ZOOM_MIN).abs() <= TOLERANCE);
        let bounds = Rect::new(0.0, 0.0, 400.0, 200.0);
        let size = Vec2::new(600.0, 400.0);
        let (fit_pan, fit_zoom) = fit(bounds, size);
        let centre_on_screen = fit_pan + bounds.center() * fit_zoom;
        assert!((centre_on_screen - size / 2.0).length() <= TOLERANCE);
        assert!(bounds.width() * fit_zoom <= size.x - 2.0 * FIT_MARGIN_PX + TOLERANCE);
    }
}
