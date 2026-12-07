//! The edit mode of the World (SCR-07): brushes that place terrain, the eraser, and
//! restoring or clearing the whole map. Each is an undoable edit of the places of the
//! world, made alike in the project and in the running simulation, while the animals
//! keep living.
use bevy::feathers::theme::ThemeBackgroundColor;
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::world::{Feature, FeatureKind};

use super::tools::{ToolButton, ToolHint, WorldTool};
use super::{TOOLBAR_GAP_PX, TOOLBAR_PAD_PX};
use crate::app::Area;
use crate::i18n::tr;
use crate::project::{Command, EditorCommand, Project, default_layout};
use crate::sim_host::SimHost;
use crate::theme::{Tooltip, UiItem, button, readout};

// ==== Config =================================================================

/// The radius each brush places, in metres (API-WLD-009).
const WATER_M: f32 = 6.0;
const FOOD_M: f32 = 8.0;
const BURROW_M: f32 = 1.5;
const BUSH_M: f32 = 4.0;
const TREE_M: f32 = 3.0;
const MUD_M: f32 = 6.0;
const COVER_M: f32 = 12.0;
const HOME_M: f32 = 2.0;

// ==== Plugin =================================================================

/// Shows the edit toolbar while an edit tool is active, and runs its buttons.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, show_toolbars.run_if(in_state(Area::World)))
        .add_observer(edit_world_on_click);
}

// ==== Components =============================================================

/// The toolbar of the World shown while testing (SCR-05).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ViewToolbar;

/// The toolbar of the World shown while editing it (SCR-07).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct EditToolbar;

/// A button that enters or leaves edit mode, or edits the whole map.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum EditAction {
    /// SCR-05-07 Enters edit mode.
    #[default]
    Start,
    /// SCR-07-04 Leaves it.
    Done,
    /// SCR-07-06 Puts the default places back.
    Restore,
    /// SCR-07-07 Takes every place away.
    Clear,
}

// ==== Commands ===============================================================

/// What a terrain edit does to the places of the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LayoutOp {
    /// API-WLD-009 Places a feature of the kind at the point, at its brush size.
    Place(FeatureKind, Vec2),
    /// API-WLD-011 Takes away the place at this index.
    Erase(usize),
    /// API-WLD-012 Puts back the places of the default world.
    Restore,
    /// API-WLD-013 Takes away every place.
    Clear,
}

/// An undoable terrain edit: the places before it, kept by `apply` for `undo`, and the
/// kind it erased, for its toast.
struct LayoutEdit {
    op: LayoutOp,
    before: Vec<Feature>,
    erased: Option<FeatureKind>,
}

impl Command for LayoutEdit {
    fn apply(&mut self, world: &mut World) {
        self.before
            .clone_from(&world.resource::<SimHost>().world.env.features);
        if let LayoutOp::Erase(index) = self.op {
            self.erased = self.before.get(index).map(|feature| feature.kind);
        }
        set_layout(world, edit_layout(&self.before, self.op));
    }

    fn undo(&mut self, world: &mut World) {
        set_layout(world, self.before.clone());
    }

    fn toast(&self) -> Option<String> {
        match self.op {
            LayoutOp::Place(..) => None,
            LayoutOp::Erase(_) => self
                .erased
                .map(|kind| tr("MSG-009").replace("{item}", tr(kind_key(kind)))),
            LayoutOp::Restore => Some(tr("MSG-018.restored").to_string()),
            LayoutOp::Clear => Some(tr("MSG-018.cleared").to_string()),
        }
    }
}

/// The history change that makes the terrain edit `op`.
pub(super) fn layout_edit(op: LayoutOp) -> EditorCommand {
    EditorCommand::Do(Box::new(LayoutEdit {
        op,
        before: Vec::new(),
        erased: None,
    }))
}

// ==== Systems ================================================================

/// Shows the edit toolbar while an edit tool is active, the test toolbar otherwise.
fn show_toolbars(
    tool: Res<WorldTool>,
    mut toolbars: Query<(&mut Node, Has<EditToolbar>), Or<(With<ViewToolbar>, With<EditToolbar>)>>,
) {
    for (mut node, is_edit) in &mut toolbars {
        let display = if is_edit == tool.is_editing() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}

/// API-WLD-008, API-WLD-012, API-WLD-013 An edit button was clicked: edit mode starts
/// with the tree brush or ends with the select tool, or the whole map is restored or
/// cleared.
fn edit_world_on_click(
    activate: On<Activate>,
    actions: Query<&EditAction>,
    mut tool: ResMut<WorldTool>,
    mut history: MessageWriter<EditorCommand>,
) {
    match actions.get(activate.entity) {
        Ok(EditAction::Start) => *tool = WorldTool::Place(FeatureKind::Tree),
        Ok(EditAction::Done) => *tool = WorldTool::Select,
        Ok(EditAction::Restore) => {
            history.write(layout_edit(LayoutOp::Restore));
        }
        Ok(EditAction::Clear) => {
            history.write(layout_edit(LayoutOp::Clear));
        }
        Err(_) => {}
    }
}

// ==== Helpers ================================================================

/// Writes `features` as the places of the world, in the project and in the running
/// simulation alike.
fn set_layout(world: &mut World, features: Vec<Feature>) {
    world
        .resource_mut::<Project>()
        .world_layout
        .clone_from(&features);
    world.resource_mut::<SimHost>().world.env.features = features;
}

/// The places after `op`; an index past the end erases nothing.
fn edit_layout(features: &[Feature], op: LayoutOp) -> Vec<Feature> {
    match op {
        LayoutOp::Place(kind, pos) => {
            let mut after = features.to_vec();
            after.push(Feature {
                kind,
                pos,
                radius: brush_radius(kind),
            });
            after
        }
        LayoutOp::Erase(index) => {
            let mut after = features.to_vec();
            if index < after.len() {
                after.remove(index);
            }
            after
        }
        LayoutOp::Restore => default_layout(),
        LayoutOp::Clear => Vec::new(),
    }
}

/// The place a click at `point` means: one it falls inside, or whose rim is within
/// `reach` metres, the one whose centre is nearest winning, so a burrow inside tall
/// grass can still be picked.
pub(super) fn feature_at(features: &[Feature], point: Vec2, reach: f32) -> Option<usize> {
    features
        .iter()
        .enumerate()
        .map(|(index, feature)| {
            let to_centre = feature.pos.distance(point);
            (index, (to_centre - feature.radius).max(0.0), to_centre)
        })
        .filter(|&(_, to_rim, _)| to_rim <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
        .map(|(index, ..)| index)
}

/// The radius the brush of `kind` places.
fn brush_radius(kind: FeatureKind) -> f32 {
    match kind {
        FeatureKind::Water => WATER_M,
        FeatureKind::Food => FOOD_M,
        FeatureKind::Burrow => BURROW_M,
        FeatureKind::Bush => BUSH_M,
        FeatureKind::Tree => TREE_M,
        FeatureKind::Mud => MUD_M,
        FeatureKind::Cover => COVER_M,
        FeatureKind::Home => HOME_M,
    }
}

/// The key of the name of a place of `kind`, in the toast that says it was deleted.
fn kind_key(kind: FeatureKind) -> &'static str {
    match kind {
        FeatureKind::Water => "MSG-009.water",
        FeatureKind::Food => "MSG-009.food",
        FeatureKind::Burrow => "MSG-009.burrow",
        FeatureKind::Bush => "MSG-009.bush",
        FeatureKind::Tree => "MSG-009.tree",
        FeatureKind::Mud => "MSG-009.mud",
        FeatureKind::Cover => "MSG-009.cover",
        FeatureKind::Home => "MSG-009.home",
    }
}

// ---- scenes -----------------------------------------------------------------

/// The edit toolbar, hidden until edit mode starts: the brushes and the eraser, the
/// hint, then restore, clear and done.
pub(super) fn edit_toolbar() -> impl Scene {
    bsn! {
        EditToolbar
        Node {
            display: Display::None,
            padding: UiRect::all(px(TOOLBAR_PAD_PX)),
            column_gap: px(TOOLBAR_GAP_PX),
            row_gap: px(TOOLBAR_GAP_PX),
            align_items: AlignItems::Center,
            flex_wrap: FlexWrap::Wrap,
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        Children [
            #segBrushes
            Node { column_gap: px(TOOLBAR_GAP_PX) }
            Children [
                @button("SCR-07-02.tree", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Tree)})
                --
                @button("SCR-07-02.bush", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Bush)})
                --
                @button("SCR-07-02.burrow", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Burrow)})
                --
                @button("SCR-07-02.water", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Water)})
                --
                @button("SCR-07-02.mud", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Mud)})
                --
                @button("SCR-07-02.cover", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Cover)})
                --
                @button("SCR-07-02.food", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Food)})
                --
                @button("SCR-07-02.home", false)
                UiItem("SCR-07-02")
                Tooltip
                ToolButton({WorldTool::Place(FeatureKind::Home)})
            ]
            --
            @button("SCR-07-03.label", false)
            #btnBrushErase
            UiItem("SCR-07-03")
            Tooltip
            ToolButton(WorldTool::Erase)
            --
            @readout()
            #lblEditHint
            UiItem("SCR-05-09")
            ToolHint
            Node { flex_grow: 1.0 }
            --
            @button("SCR-07-06.label", false)
            #btnWorldReset
            UiItem("SCR-07-06")
            Tooltip
            EditAction::Restore
            --
            @button("SCR-07-07.label", false)
            #btnWorldClear
            UiItem("SCR-07-07")
            Tooltip
            EditAction::Clear
            --
            @button("SCR-07-04.label", true)
            #btnDoneEditing
            UiItem("SCR-07-04")
            Tooltip
            EditAction::Done
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use noetic::noetic_core::rng::Rng;

    use super::*;
    use crate::sim_host::world_from;

    /// A world with the new project and a simulation built from it.
    fn world() -> World {
        let project = Project::new();
        let mut world = World::new();
        world.insert_resource(SimHost {
            world: world_from(&project),
            running: false,
            speed: 1.0,
            accumulator: 0.0,
            rng: Rng::seed(0),
        });
        world.insert_resource(project);
        world
    }

    /// The places of the project and of the simulation.
    fn layouts(world: &World) -> (Vec<Feature>, Vec<Feature>) {
        (
            world.resource::<Project>().world_layout.clone(),
            world.resource::<SimHost>().world.env.features.clone(),
        )
    }

    // ---- LayoutEdit ---------------------------------------------------------

    /// UT-119 Erasing a place takes it from the project and the simulation alike and
    /// says so with its name, and undo puts it back in both.
    #[test]
    fn erasing_and_undoing_keep_project_and_simulation_alike() {
        let mut world = world();
        let (start, _) = layouts(&world);
        let Some(first) = start.first().copied() else {
            panic!("the default world has places");
        };
        let mut edit = LayoutEdit {
            op: LayoutOp::Erase(0),
            before: Vec::new(),
            erased: None,
        };
        edit.apply(&mut world);
        let (project, sim) = layouts(&world);
        assert_eq!(project, sim);
        assert_eq!(project.len(), start.len() - 1);
        assert_eq!(
            edit.toast(),
            Some(tr("MSG-009").replace("{item}", tr(kind_key(first.kind))))
        );
        edit.undo(&mut world);
        assert_eq!(layouts(&world), (start.clone(), start));
    }

    // ---- edit_layout --------------------------------------------------------

    /// UT-120 A brush adds one place of its kind and size where it was used, clear
    /// leaves none, restore gives the default world, and an erase past the end
    /// changes nothing.
    #[test]
    fn each_terrain_edit_does_what_it_names() {
        let start = default_layout();
        let at = Vec2::new(5.0, -5.0);
        let placed = edit_layout(&start, LayoutOp::Place(FeatureKind::Mud, at));
        assert_eq!(placed.len(), start.len() + 1);
        assert_eq!(
            placed.last(),
            Some(&Feature {
                kind: FeatureKind::Mud,
                pos: at,
                radius: MUD_M,
            })
        );
        assert!(edit_layout(&start, LayoutOp::Clear).is_empty());
        assert_eq!(edit_layout(&[], LayoutOp::Restore), start);
        assert_eq!(edit_layout(&start, LayoutOp::Erase(start.len())), start);
    }

    // ---- feature_at ---------------------------------------------------------

    /// UT-121 A click picks the place it falls in, the one with the nearest centre
    /// when it falls in two, one whose rim is within reach, and nothing farther.
    #[test]
    fn a_click_picks_the_place_under_it() {
        let place = |kind, x: f32, radius| Feature {
            kind,
            pos: Vec2::new(x, 0.0),
            radius,
        };
        let features = [
            place(FeatureKind::Cover, 0.0, COVER_M),
            place(FeatureKind::Burrow, COVER_M / 2.0, BURROW_M),
            place(FeatureKind::Tree, COVER_M * 4.0, TREE_M),
        ];
        assert_eq!(feature_at(&features, Vec2::ZERO, 0.0), Some(0));
        assert_eq!(
            feature_at(&features, Vec2::new(COVER_M / 2.0, 0.0), 0.0),
            Some(1)
        );
        let near_tree = Vec2::new(COVER_M * 4.0 - TREE_M - 1.0, 0.0);
        assert_eq!(feature_at(&features, near_tree, 2.0), Some(2));
        assert_eq!(feature_at(&features, near_tree, 0.5), None);
    }
}
