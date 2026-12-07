//! MOD-060 The tools of the World area (RES-09 WorldTool): select an animal, place
//! the test player, drop food, add an animal, and in edit mode place or erase terrain,
//! each a click on the map, with a hint of what the tool does.
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use bevy::window::PrimaryWindow;
use noetic::noetic_core::agent::{Agent, spawn_agent};
use noetic::noetic_core::world::{
    Feature, FeatureKind, Motion, SimWorld, Stimulus, StimulusKind, WorldView, motion_at,
};

use super::WorldCanvas;
use super::camera::WorldCamera;
use super::edit::{LayoutOp, feature_at, layout_edit};
use crate::app::Area;
use crate::i18n::tr;
use crate::project::{EditorCommand, Selection};
use crate::sim_host::SimHost;
use crate::theme::{ButtonVariant, highlight};

// ==== Config =================================================================

/// How far the pointer may move between press and release for a click, in pixels.
const CLICK_SLOP_PX: f32 = 4.0;
/// How far from an animal a click still picks it: at least this many metres, or this
/// many pixels at the zoom shown.
const PICK_RADIUS_M: f32 = 1.5;
const PICK_RADIUS_PX: f32 = 8.0;
/// How wide a patch of dropped food is, in metres.
const FOOD_DROP_M: f32 = 3.0;

// ==== Plugin =================================================================

/// Runs the active tool on the map and keeps the toolbar and the hint in step.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<WorldTool>()
        .init_resource::<AnimalSpecies>()
        .add_systems(
            Update,
            (use_tool, light_tool, show_hint).run_if(in_state(Area::World)),
        )
        .add_observer(set_tool_on_click);
}

// ==== Components =============================================================

/// A tool button of the toolbar: the tool it picks.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ToolButton(pub WorldTool);

/// SCR-05-09 The hint of the active tool.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ToolHint;

// ==== Resources ==============================================================

/// RES-09 The tool a click on the map uses.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum WorldTool {
    /// SCR-05-01 Click an animal to inspect it; drag the background to pan.
    #[default]
    Select,
    /// SCR-05-02 Click or drag to move the test player.
    Player,
    /// SCR-05-04 Click to drop food.
    Food,
    /// SCR-05-05 Click to add an animal.
    Animal,
    /// SCR-07-02 Click to place terrain of the kind.
    Place(FeatureKind),
    /// SCR-07-03 Click a place to delete it.
    Erase,
}

/// RES-09 The species the Animal tool adds; `None` until the tool is first picked.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct AnimalSpecies(Option<String>);

impl WorldTool {
    /// The i18n key of what the tool does, for the hint.
    fn hint(self) -> &'static str {
        match self {
            WorldTool::Select => "SCR-05-09.select",
            WorldTool::Player => "SCR-05-09.player",
            WorldTool::Food => "SCR-05-09.food",
            WorldTool::Animal => "SCR-05-09.animal",
            WorldTool::Place(_) => "SCR-05-09.place",
            WorldTool::Erase => "SCR-05-09.erase",
        }
    }

    /// Whether the tool edits the terrain, which is what edit mode is (API-WLD-008).
    pub(super) fn is_editing(self) -> bool {
        matches!(self, WorldTool::Place(_) | WorldTool::Erase)
    }
}

// ==== Systems ================================================================

/// API-WLD-003 A tool button was clicked: that tool becomes the active one. The
/// Animal tool starts on the species of the animal selected, and a click on it while
/// it is active steps to the next species, which the hint names (SCR-05-05).
fn set_tool_on_click(
    activate: On<Activate>,
    buttons: Query<&ToolButton>,
    host: Res<SimHost>,
    selection: Res<Selection>,
    mut tool: ResMut<WorldTool>,
    mut animal: ResMut<AnimalSpecies>,
) {
    let Ok(ToolButton(picked)) = buttons.get(activate.entity) else {
        return;
    };
    if *picked == WorldTool::Animal {
        let names: Vec<&str> = host.world.species.keys().map(String::as_str).collect();
        let selected = selection
            .agent
            .and_then(|index| host.world.agents.get(index))
            .map(|agent| agent.species.as_str());
        animal.0 = if *tool == WorldTool::Animal {
            next_species(&names, animal.0.as_deref())
        } else {
            selected
                .or(animal.0.as_deref())
                .or(names.first().copied())
                .map(ToString::to_string)
        };
    }
    *tool = *picked;
}

/// API-WLD-004, API-WLD-005, API-WLD-009, API-WLD-011, API-WLD-014 Does what the
/// active tool does where the map was clicked; the player tool also follows a drag,
/// walking or running by its speed. Terrain edits go through the history.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn use_tool(
    time: Res<Time<Real>>,
    mouse: Res<ButtonInput<MouseButton>>,
    tool: Res<WorldTool>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<&Hovered, With<WorldCanvas>>,
    camera: Single<(&Camera, &GlobalTransform, &Projection), With<WorldCamera>>,
    mut pressed_at: Local<Option<Vec2>>,
    animal: Res<AnimalSpecies>,
    mut host: ResMut<SimHost>,
    mut selection: ResMut<Selection>,
    mut history: MessageWriter<EditorCommand>,
) {
    let (camera, camera_transform, projection) = *camera;
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let Ok(point) = camera.viewport_to_world_2d(camera_transform, cursor) else {
        return;
    };
    if mouse.just_pressed(MouseButton::Left) && canvas.0 {
        *pressed_at = Some(cursor);
    }
    let Some(from) = *pressed_at else {
        return;
    };
    if *tool == WorldTool::Player && mouse.pressed(MouseButton::Left) {
        let last = player_pos(&host.world);
        let dt = time.delta_secs();
        let speed = match last {
            Some(last) if dt > 0.0 => last.distance(point) / dt,
            _ => 0.0,
        };
        place_player(&mut host.world, point, motion_at(speed));
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    *pressed_at = None;
    if *tool == WorldTool::Player {
        place_player(&mut host.world, point, Motion::Still);
    }
    if from.distance(cursor) > CLICK_SLOP_PX {
        return;
    }
    let metres_per_px = match projection {
        Projection::Orthographic(projection) => projection.scale,
        _ => 1.0,
    };
    let reach = PICK_RADIUS_M.max(PICK_RADIUS_PX * metres_per_px);
    match *tool {
        WorldTool::Select => selection.agent = pick_agent(&host.world.agents, point, reach),
        WorldTool::Food => host.world.env.features.push(Feature {
            kind: FeatureKind::Food,
            pos: point,
            radius: FOOD_DROP_M,
        }),
        WorldTool::Animal => {
            let seed = u64::from(host.rng.below(u32::MAX));
            if let Some(species) = &animal.0 {
                spawn_agent(&mut host.world, species, point, seed);
            }
        }
        WorldTool::Place(kind) => {
            history.write(layout_edit(LayoutOp::Place(kind, point)));
        }
        WorldTool::Erase => {
            if let Some(index) = feature_at(&host.world.env.features, point, reach) {
                history.write(layout_edit(LayoutOp::Erase(index)));
            }
        }
        WorldTool::Player => {}
    }
}

/// Lights the button of the active tool.
fn light_tool(tool: Res<WorldTool>, mut buttons: Query<(&ToolButton, &mut ButtonVariant)>) {
    for (ToolButton(target), mut variant) in &mut buttons {
        let lit = highlight(*target == *tool);
        if *variant != lit {
            *variant = lit;
        }
    }
}

/// API-WLD-003 step 2 Shows what the active tool does, in the hint of either toolbar,
/// with the species the Animal tool adds.
fn show_hint(
    tool: Res<WorldTool>,
    animal: Res<AnimalSpecies>,
    mut hints: Query<&mut Text, With<ToolHint>>,
) {
    let species = animal.0.as_deref().unwrap_or_default();
    let words = tr(tool.hint()).replace("{item}", species);
    for mut hint in &mut hints {
        if hint.0 != words {
            hint.0 = words.to_string();
        }
    }
}

// ==== Helpers ================================================================

/// The species after `current` in `names`, round to the first after the last.
fn next_species(names: &[&str], current: Option<&str>) -> Option<String> {
    let at = current.and_then(|current| names.iter().position(|&name| name == current));
    let next = at.map_or(0, |at| (at + 1) % names.len());
    names.get(next).map(ToString::to_string)
}

/// API-WLD-014 The animal a click at `point` picks: the nearest within `radius`
/// metres, or none.
fn pick_agent(agents: &[Agent], point: Vec2, radius: f32) -> Option<usize> {
    agents
        .iter()
        .enumerate()
        .map(|(index, agent)| (index, agent.pos.distance(point)))
        .filter(|&(_, distance)| distance <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Where the test player stands, if it is in the world.
fn player_pos(world: &SimWorld) -> Option<Vec2> {
    world
        .env
        .stimuli
        .iter()
        .find(|stimulus| stimulus.kind == StimulusKind::Player)
        .map(|stimulus| stimulus.pos)
}

/// API-WLD-004 Puts the one test player of the world at `pos`, moving as `motion`
/// says, hidden while it stands in tall grass.
fn place_player(world: &mut SimWorld, pos: Vec2, motion: Motion) {
    let in_cover = world.env.nearest(FeatureKind::Cover, pos, 0.0).is_some();
    world
        .env
        .stimuli
        .retain(|stimulus| stimulus.kind != StimulusKind::Player);
    world.env.stimuli.push(Stimulus {
        kind: StimulusKind::Player,
        pos,
        motion,
        in_cover,
    });
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;
    use crate::sim_host::world_from;

    // ---- pick_agent ---------------------------------------------------------

    /// UT-110 A click picks the nearest animal within the radius, and a click on
    /// nothing picks none.
    #[test]
    fn a_click_picks_the_nearest_animal_in_reach() {
        let world = world_from(&Project::new());
        let Some(first) = world.agents.first() else {
            panic!("the new project has animals");
        };
        let near = first.pos + Vec2::X * (PICK_RADIUS_M / 4.0);
        assert_eq!(pick_agent(&world.agents, near, PICK_RADIUS_M), Some(0));
        let empty = Vec2::splat(1e4);
        assert_eq!(pick_agent(&world.agents, empty, PICK_RADIUS_M), None);
    }

    // ---- next_species -------------------------------------------------------

    /// UT-208 Clicking the Animal tool again steps through the species and round to
    /// the first, and a species gone starts again from the first.
    #[test]
    fn the_animal_tool_steps_through_the_species() {
        let names = ["bird", "deer", "rabbit"];
        assert_eq!(
            next_species(&names, Some("deer")).as_deref(),
            Some("rabbit")
        );
        assert_eq!(
            next_species(&names, Some("rabbit")).as_deref(),
            Some("bird")
        );
        assert_eq!(next_species(&names, Some("boar")).as_deref(), Some("bird"));
        assert_eq!(next_species(&[], None), None);
    }

    // ---- place_player -------------------------------------------------------

    /// UT-111 The world holds one test player, wherever it was put last, and a player
    /// in tall grass is in cover.
    #[test]
    fn there_is_one_player_and_tall_grass_hides_it() {
        let mut world = world_from(&Project::new());
        let Some(grass) = world
            .env
            .features
            .iter()
            .find(|feature| feature.kind == FeatureKind::Cover)
            .copied()
        else {
            panic!("the default world has tall grass");
        };
        place_player(&mut world, Vec2::ZERO, Motion::Walk);
        place_player(&mut world, grass.pos, Motion::Still);
        let players: Vec<_> = world
            .env
            .stimuli
            .iter()
            .filter(|stimulus| stimulus.kind == StimulusKind::Player)
            .collect();
        assert_eq!(players.len(), 1);
        assert!(
            players
                .iter()
                .all(|player| player.in_cover && player.pos == grass.pos)
        );
    }
}
