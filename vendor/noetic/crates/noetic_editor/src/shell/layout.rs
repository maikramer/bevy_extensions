//! MOD-045 The window frame: a top bar, a body of four columns (the area rail, the
//! Project panel, the main view and the Details panel) and a status bar, at the sizes
//! of the prototype, and the two side panels that hide and show. Each part carries the
//! object name and item of the External Design.
use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor};
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;

use super::dialog::DialogRequest;
use super::nav::GoToArea;
use super::status::{ClockText, StatusText};
use crate::app::Area;
use crate::sim_host::{SPEEDS, TimeControl};
use crate::theme::{
    ButtonVariant, Tooltip, UiItem, button, highlight, readout, text, text_dim, tool_button,
};

// ==== Config =================================================================

/// The least height of the top bar and of the status bar.
const TOP_BAR_MIN_PX: f32 = 50.0;
const STATUS_BAR_MIN_PX: f32 = 28.0;
/// The space at either end of the two bars, and between the groups of the top bar.
const BAR_PAD_PX: f32 = 12.0;
const TOP_BAR_GAP_PX: f32 = 14.0;
/// The space between the time controls, and between the buttons of the speeds.
const CONTROL_GAP_PX: f32 = 6.0;
const SEGMENT_GAP_PX: f32 = 2.0;
/// The widths of the columns around the main view.
const RAIL_W_PX: f32 = 92.0;
const PROJECT_W_PX: f32 = 270.0;
const DETAILS_W_PX: f32 = 340.0;
/// The space inside the rail and the panels, and between the rail buttons.
const PANEL_PAD_PX: f32 = 8.0;
const RAIL_GAP_PX: f32 = 4.0;
/// The lines between the parts of the frame.
const LINE_PX: f32 = 1.0;

// ==== Plugin =================================================================

/// Spawns the frame once, when the editor starts (SYS-12), and hides or shows the
/// side panels.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<ShellLayout>()
        .add_systems(Startup, spawn_shell)
        .add_systems(Update, apply_layout.run_if(resource_changed::<ShellLayout>))
        .add_observer(toggle_panel_on_click)
        .add_observer(connect_on_click);
}

// ==== Components =============================================================

/// Which side panel: Project on the left, Details on the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PanelSide {
    #[default]
    Left,
    Right,
}

/// A side panel, hidden while the layout has it closed.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Panel(PanelSide);

/// A control that hides or shows a side panel.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct TogglePanel(PanelSide);

/// A toggle of the top bar, lit while its panel is open.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LitWhenOpen;

/// SCR-01-10 The Connect to game button, which remote debug lights while connected.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ConnectGame;

/// The part of the Project panel under its header, which the area shown fills.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ProjectBody;

/// The part of the Details panel under its header, where what is selected shows.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct DetailsBody;

/// The main view, where the area that is shown spawns its view.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct MainView;

// ==== Resources ==============================================================

/// RES-08 Which side panels are open. The main view keeps its column either way.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ShellLayout {
    pub left_open: bool,
    pub right_open: bool,
}

impl Default for ShellLayout {
    fn default() -> Self {
        ShellLayout {
            left_open: true,
            right_open: true,
        }
    }
}

// ==== Systems ================================================================

/// API-APP-008 Spawns the frame: the top bar with the logo and the panel toggles, the
/// rail, the Project panel, the main view, the Details panel and the status bar.
fn spawn_shell(mut commands: Commands) {
    commands.spawn_scene(shell());
}

/// API-APP-002 A panel toggle or collapse button was clicked: that panel hides or
/// shows.
fn toggle_panel_on_click(
    activate: On<Activate>,
    toggles: Query<&TogglePanel>,
    mut layout: ResMut<ShellLayout>,
) {
    if let Ok(TogglePanel(side)) = toggles.get(activate.entity) {
        toggle_panel(&mut layout, *side);
    }
}

/// API-APP-003 The Connect to game button was clicked: its dialog opens.
fn connect_on_click(
    activate: On<Activate>,
    buttons: Query<(), With<ConnectGame>>,
    mut dialogs: MessageWriter<DialogRequest>,
) {
    if buttons.contains(activate.entity) {
        dialogs.write(DialogRequest::Connect);
    }
}

/// Shows the panels the layout has open, hides the others, and lights the top-bar
/// toggle of each open panel.
fn apply_layout(
    layout: Res<ShellLayout>,
    mut panels: Query<(&Panel, &mut Node)>,
    mut toggles: Query<(&TogglePanel, &mut ButtonVariant), With<LitWhenOpen>>,
) {
    for (Panel(side), mut node) in &mut panels {
        node.display = if is_open(&layout, *side) {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (TogglePanel(side), mut variant) in &mut toggles {
        *variant = highlight(is_open(&layout, *side));
    }
}

// ==== Helpers ================================================================

/// API-APP-002 Hides the panel on `side` if it is open, shows it if it is hidden.
pub(super) fn toggle_panel(layout: &mut ShellLayout, side: PanelSide) {
    match side {
        PanelSide::Left => layout.left_open = !layout.left_open,
        PanelSide::Right => layout.right_open = !layout.right_open,
    }
}

/// Whether the panel on `side` is open.
fn is_open(layout: &ShellLayout, side: PanelSide) -> bool {
    match side {
        PanelSide::Left => layout.left_open,
        PanelSide::Right => layout.right_open,
    }
}

// ---- scenes -----------------------------------------------------------------

/// The whole window: the top bar, the body and the status bar, one under the other.
fn shell() -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
        }
        // no background: every part paints its own, and the world map shows through
        // the canvas of the World view
        Children [
            @top_bar()
            --
            @body()
            --
            @status_bar()
        ]
    }
}

/// SCR-01-01 The top bar: the logo and product name (API-APP-010) on the left, the
/// Connect to game button and the panel toggles on the right. The logo is text until the editor has an image of it.
fn top_bar() -> impl Scene {
    bsn! {
        #hdrTop
        UiItem("SCR-01-01")
        Node {
            min_height: px(TOP_BAR_MIN_PX),
            padding: UiRect::horizontal(px(BAR_PAD_PX)),
            align_items: AlignItems::Center,
            column_gap: px(TOP_BAR_GAP_PX),
            border: UiRect::bottom(px(LINE_PX)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        Children [
            @text("SCR-01-02.label")
            #imgLogo
            UiItem("SCR-01-02")
            --
            @time_controls()
            --
            Node { flex_grow: 1.0 }
            --
            @button("SCR-01-10.label", false)
            #btnConnectGame
            UiItem("SCR-01-10")
            Tooltip
            ConnectGame
            --
            @button("SCR-01-07.label", true)
            #tglProjectPanel
            UiItem("SCR-01-07")
            Tooltip
            TogglePanel(PanelSide::Left)
            LitWhenOpen
            --
            @button("SCR-01-08.label", true)
            #tglDetailsPanel
            UiItem("SCR-01-08")
            Tooltip
            TogglePanel(PanelSide::Right)
            LitWhenOpen
        ]
    }
}

/// SCR-01-03…06 The time controls: play or pause, step, the speeds and the clock.
fn time_controls() -> impl Scene {
    bsn! {
        Node {
            align_items: AlignItems::Center,
            column_gap: px(CONTROL_GAP_PX),
        }
        Children [
            @button("SCR-01-03.pause", false)
            #btnPlayPause
            UiItem("SCR-01-03")
            Tooltip
            TimeControl::PlayPause
            --
            @button("SCR-01-04.label", false)
            #btnStep
            UiItem("SCR-01-04")
            Tooltip
            TimeControl::Step
            --
            #segSpeed
            Node { column_gap: px(SEGMENT_GAP_PX) }
            Children [
                @button("SCR-01-05.half", false)
                UiItem("SCR-01-05")
                Tooltip
                TimeControl::Speed({SPEEDS[0]})
                --
                @button("SCR-01-05.one", true)
                UiItem("SCR-01-05")
                Tooltip
                TimeControl::Speed({SPEEDS[1]})
                --
                @button("SCR-01-05.four", false)
                UiItem("SCR-01-05")
                Tooltip
                TimeControl::Speed({SPEEDS[2]})
                --
                @button("SCR-01-05.sixteen", false)
                UiItem("SCR-01-05")
                Tooltip
                TimeControl::Speed({SPEEDS[3]})
            ]
            --
            @readout()
            #lblClock
            UiItem("SCR-01-06")
            ClockText
        ]
    }
}

/// The four columns between the two bars; the main view takes the width left over.
fn body() -> impl Scene {
    bsn! {
        Node {
            flex_grow: 1.0,
            min_height: px(0),
        }
        Children [
            @rail()
            --
            #pnlProject
            UiItem("SCR-01-16")
            Panel(PanelSide::Left)
            Node {
                width: px(PROJECT_W_PX),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(PANEL_PAD_PX)),
                border: UiRect::right(px(LINE_PX)),
            }
            ThemeBackgroundColor(tokens::PANE_BODY_BG)
            ThemeBorderColor(tokens::PANE_HEADER_BORDER)
            Children [
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                }
                Children [
                    @text_dim("SCR-01-16.label")
                    --
                    @tool_button("SCR-01-17.label")
                    #btnCollapseProject
                    UiItem("SCR-01-17")
                    Tooltip
                    TogglePanel(PanelSide::Left)
                ]
                --
                ProjectBody
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::top(px(PANEL_PAD_PX)),
                }
            ]
            --
            #pnlMain
            UiItem("SCR-01-18")
            MainView
            Node {
                flex_grow: 1.0,
                min_width: px(0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
            }
            --
            #pnlDetails
            UiItem("SCR-01-19")
            Panel(PanelSide::Right)
            Node {
                width: px(DETAILS_W_PX),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(PANEL_PAD_PX)),
                border: UiRect::left(px(LINE_PX)),
            }
            ThemeBackgroundColor(tokens::PANE_BODY_BG)
            ThemeBorderColor(tokens::PANE_HEADER_BORDER)
            Children [
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                }
                Children [
                    @text_dim("SCR-01-19.label")
                    --
                    @tool_button("SCR-01-20.label")
                    #btnCollapseDetails
                    UiItem("SCR-01-20")
                    Tooltip
                    TogglePanel(PanelSide::Right)
                ]
                --
                DetailsBody
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::top(px(PANEL_PAD_PX)),
                }
            ]
        ]
    }
}

/// SCR-01-11 The area rail, one button per area, the one shown lit (API-APP-001).
fn rail() -> impl Scene {
    bsn! {
        #navAreaBar
        UiItem("SCR-01-11")
        Node {
            width: px(RAIL_W_PX),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            row_gap: px(RAIL_GAP_PX),
            padding: UiRect::all(px(PANEL_PAD_PX)),
            border: UiRect::right(px(LINE_PX)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        Children [
            @button("SCR-01-12.label", true)
            #navBrain
            UiItem("SCR-01-12")
            Tooltip
            GoToArea(Area::Brain)
            --
            @button("SCR-01-13.label", false)
            #navWorld
            UiItem("SCR-01-13")
            Tooltip
            GoToArea(Area::World)
            --
            @button("SCR-01-15.label", false)
            #navIndividuals
            UiItem("SCR-01-15")
            Tooltip
            GoToArea(Area::Individuals)
        ]
    }
}

/// SCR-01-21 The status bar, which `status` fills in (API-APP-007).
fn status_bar() -> impl Scene {
    bsn! {
        #barStatus
        UiItem("SCR-01-21")
        Node {
            min_height: px(STATUS_BAR_MIN_PX),
            padding: UiRect::horizontal(px(BAR_PAD_PX)),
            align_items: AlignItems::Center,
            border: UiRect::top(px(LINE_PX)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        Children [ @readout() StatusText ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- toggle_panel -------------------------------------------------------

    /// UT-035 Hiding a panel twice gives back the layout the editor started with, and
    /// each side moves only its own panel.
    #[test]
    fn toggling_twice_restores_the_layout() {
        let mut layout = ShellLayout::default();
        toggle_panel(&mut layout, PanelSide::Left);
        assert!(!layout.left_open && layout.right_open);
        toggle_panel(&mut layout, PanelSide::Left);
        assert_eq!(layout, ShellLayout::default());
    }

    // ---- shell --------------------------------------------------------------

    /// UT-034 Every button of the frame carries its External Design item and a
    /// tooltip, with its words in the table.
    #[test]
    fn every_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(shell());
    }
}
