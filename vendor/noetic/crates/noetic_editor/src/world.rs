//! The World area (SCR-05): the test playground, the simulation seen from above, with
//! its toolbar over the map.
use bevy::feathers::theme::ThemeBackgroundColor;
use bevy::feathers::tokens;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;

use crate::app::Area;
use crate::shell::{AreaView, MainView};
use crate::theme::{Tooltip, UiItem, button, readout, tool_button};

mod camera;
mod clock;
mod edit;
mod factions;
mod list;
mod tools;
mod view;

use camera::CameraAction;
use clock::day_row;
use edit::{EditAction, ViewToolbar, edit_toolbar};
use tools::{ToolButton, ToolHint, WorldTool};

// ==== Config =================================================================

/// The space around and between the tools of the toolbar.
const TOOLBAR_PAD_PX: f32 = 6.0;
const TOOLBAR_GAP_PX: f32 = 4.0;

// ==== Plugin =================================================================

/// Builds the World area: its view, its camera and what the map draws.
pub(super) fn plugin(app: &mut App) {
    app.add_plugins((
        camera::plugin,
        clock::plugin,
        edit::plugin,
        factions::plugin,
        list::plugin,
        tools::plugin,
        view::plugin,
    ))
    .add_systems(OnEnter(Area::World), spawn_world_area);
}

// ==== Components =============================================================

/// SCR-05-08 The part of the World view the map shows through.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct WorldCanvas;

// ==== Systems ================================================================

/// Spawns the World view in the main view: the toolbar, then the map below it.
fn spawn_world_area(mut commands: Commands, main: Single<Entity, With<MainView>>) {
    commands.spawn_scene(world_area()).insert((
        AreaView(Area::World),
        DespawnOnExit(Area::World),
        ChildOf(*main),
    ));
}

// ==== Helpers ================================================================

/// The World view: the test toolbar, or the edit toolbar in its place while editing,
/// the canvas the map camera draws into, and the day row under it.
fn world_area() -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
        }
        Children [
            ViewToolbar
            Node {
                padding: UiRect::all(px(TOOLBAR_PAD_PX)),
                column_gap: px(TOOLBAR_GAP_PX),
                align_items: AlignItems::Center,
            }
            ThemeBackgroundColor(tokens::PANE_HEADER_BG)
            Children [
                @button("SCR-05-01.label", true)
                #btnToolSelect
                UiItem("SCR-05-01")
                Tooltip
                ToolButton(WorldTool::Select)
                --
                @button("SCR-05-02.label", false)
                #btnToolPlayer
                UiItem("SCR-05-02")
                Tooltip
                ToolButton(WorldTool::Player)
                --
                @button("SCR-05-04.label", false)
                #btnToolFood
                UiItem("SCR-05-04")
                Tooltip
                ToolButton(WorldTool::Food)
                --
                @button("SCR-05-05.label", false)
                #btnToolAddAnimal
                UiItem("SCR-05-05")
                Tooltip
                ToolButton(WorldTool::Animal)
                --
                @button("SCR-05-07.label", false)
                #btnEditWorld
                UiItem("SCR-05-07")
                Tooltip
                EditAction::Start
                --
                @readout()
                #lblHint
                UiItem("SCR-05-09")
                ToolHint
                Node { flex_grow: 1.0 }
                --
                @tool_button("SCR-05-13.out")
                #btnWorldZoomOut
                UiItem("SCR-05-13")
                Tooltip
                CameraAction::ZoomOut
                --
                @tool_button("SCR-05-13.in")
                #btnWorldZoomIn
                UiItem("SCR-05-13")
                Tooltip
                CameraAction::ZoomIn
                --
                @tool_button("SCR-05-14.label")
                #btnWorldFit
                UiItem("SCR-05-14")
                Tooltip
                CameraAction::Fit
            ]
            --
            @edit_toolbar()
            --
            #cnvWorld
            UiItem("SCR-05-08")
            WorldCanvas
            Hovered
            Node { flex_grow: 1.0 }
            --
            @day_row()
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- world_area ---------------------------------------------------------

    /// UT-034 Every button of the World view carries its External Design item and a
    /// tooltip, with its words in the table.
    #[test]
    fn every_world_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(world_area());
    }
}
