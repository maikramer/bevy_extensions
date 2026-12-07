//! The libraries of the Brain area, in the Project panel (SCR-02-07 to SCR-02-09):
//! the species' activities, with a button for a new one, the reaction types, and
//! while a game is connected the actions it registered. A click on an activity gives
//! it to Choose, on a reaction type or a game action adds one after Threat, each
//! connected at the end.
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::model::Reaction;

use super::BrainGraphs;
use super::activity::{ActivityChange, activity_edit};
use super::camera::GraphView;
use super::details::{REACTIONS, ReactionPreset};
use super::edit::{GraphOp, graph_edit};
use super::model::{BrainGraph, FixedKind, NodeKind};
use crate::app::{Area, EditorSet};
use crate::game::ConnectedGame;
use crate::i18n::tr;
use crate::project::{EditorCommand, Project, unique_name};
use crate::shell::{DialogRequest, ProjectBody, ToastRequest};
use crate::theme::{Tooltip, UiItem, button, highlight, named_button, text_dim, tool_button};

// ==== Config =================================================================

/// The space between the parts of the libraries and between their rows.
const GAP_PX: f32 = 6.0;
const ROW_GAP_PX: f32 = 2.0;

// ==== Plugin =================================================================

/// Shows the libraries in the Project panel while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    // the first OnEnter runs before Startup, when there is no panel to fill yet
    app.add_systems(OnEnter(Area::Brain), spawn_library)
        .add_systems(PostStartup, spawn_library)
        .add_systems(
            Update,
            fill_library
                .in_set(EditorSet::Views)
                .run_if(in_state(Area::Brain)),
        )
        .add_observer(use_library_on_click);
}

// ==== Components =============================================================

/// The root of the libraries, in the Project panel.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LibraryRoot;

/// A row of the libraries, written again when the species changes.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LibraryPart;

/// What a button of the libraries does.
#[derive(Component, Debug, Clone, PartialEq, Default)]
enum LibraryAction {
    /// SCR-02-08 Creates an empty activity.
    #[default]
    NewActivity,
    /// SCR-02-07 Gives this activity to Choose.
    AddActivity(String),
    /// SCR-02-09 Adds a reaction of this type after Threat.
    AddReaction(ReactionPreset, &'static str),
    /// SCR-02-26 Adds a custom reaction running the game's action of this name.
    AddGameAction(String),
    /// SCR-02-04 Opens the Import dialog.
    Import,
    /// SCR-02-06 Opens the Export dialog of the species.
    Export(String),
    /// SCR-02-05 Shows the brain of this species.
    Show(String),
}

// ==== Systems ================================================================

/// Spawns the root of the libraries in the Project panel, with the Brain view.
fn spawn_library(mut commands: Commands, body: Single<Entity, With<ProjectBody>>) {
    commands.spawn((
        LibraryRoot,
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(ROW_GAP_PX),
            ..default()
        },
        DespawnOnExit(Area::Brain),
        ChildOf(*body),
    ));
}

/// Writes the rows of the libraries whenever the species, its activities or the
/// connected game change.
fn fill_library(
    mut commands: Commands,
    view: Res<GraphView>,
    project: Res<Project>,
    game: Res<ConnectedGame>,
    root: Single<(Entity, Ref<LibraryRoot>)>,
    parts: Query<Entity, With<LibraryPart>>,
    mut shown: Local<Option<(Option<String>, Option<String>)>>,
) {
    let (root, library) = *root;
    let now = (view.species.clone(), view.open_activity.clone());
    let unchanged = !project.is_changed() && !game.is_changed() && !library.is_added();
    if shown.as_ref() == Some(&now) && unchanged {
        return;
    }
    *shown = Some(now);
    for part in &parts {
        commands.entity(part).despawn();
    }
    // the step types of an open activity fill the panel instead (steps.rs)
    if view.open_activity.is_some() {
        return;
    }
    let add = |commands: &mut Commands, scene: Entity, action: Option<LibraryAction>| {
        let mut part = commands.entity(scene);
        part.insert((LibraryPart, ChildOf(root)));
        if let Some(action) = action {
            part.insert(action);
        }
    };
    let header = commands.spawn_scene(species_header()).id();
    add(&mut commands, header, None);
    for name in project.species.keys() {
        let shown = view.species.as_ref() == Some(name);
        let row = commands.spawn_scene(species_row(name.clone())).id();
        // lit while its brain is shown
        commands.entity(row).insert(highlight(shown));
        add(&mut commands, row, Some(LibraryAction::Show(name.clone())));
        let export = commands.spawn_scene(export_button()).id();
        commands
            .entity(export)
            .insert((LibraryAction::Export(name.clone()), ChildOf(row)));
    }
    let header = commands.spawn_scene(activities_header()).id();
    add(&mut commands, header, None);
    let species = view
        .species
        .as_deref()
        .and_then(|name| project.species.get(name));
    for name in species
        .into_iter()
        .flat_map(|species| species.activities.keys())
    {
        let row = commands.spawn_scene(activity_row(name.clone())).id();
        add(
            &mut commands,
            row,
            Some(LibraryAction::AddActivity(name.clone())),
        );
    }
    let header = commands.spawn_scene(reactions_header()).id();
    add(&mut commands, header, None);
    for (key, preset) in REACTIONS {
        let row = commands.spawn_scene(reaction_row(key)).id();
        add(
            &mut commands,
            row,
            Some(LibraryAction::AddReaction(preset, key)),
        );
    }
    if game.extensions.actions.is_empty() {
        return;
    }
    let header = commands.spawn_scene(game_actions_header()).id();
    add(&mut commands, header, None);
    for name in &game.extensions.actions {
        let row = commands.spawn_scene(game_action_row(name.clone())).id();
        add(
            &mut commands,
            row,
            Some(LibraryAction::AddGameAction(name.clone())),
        );
    }
}

/// API-BRN-008, API-BRN-026, API-APP-003 A library button was clicked: a new
/// activity joins the library, an activity joins Choose unless it is there already,
/// a reaction of the type or running the game's action joins Threat, or the Import
/// or Export dialog opens.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn use_library_on_click(
    activate: On<Activate>,
    actions: Query<&LibraryAction>,
    mut view: ResMut<GraphView>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut history: MessageWriter<EditorCommand>,
    mut toasts: MessageWriter<ToastRequest>,
    mut dialogs: MessageWriter<DialogRequest>,
) {
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    match action {
        LibraryAction::Show(species) => {
            if view.species.as_ref() != Some(species) {
                *view = GraphView {
                    species: Some(species.clone()),
                    ..GraphView::default()
                };
            }
            return;
        }
        LibraryAction::Import => {
            dialogs.write(DialogRequest::Import);
            return;
        }
        LibraryAction::Export(species) => {
            dialogs.write(DialogRequest::Export(species.clone()));
            return;
        }
        _ => {}
    }
    let Some(name) = view.species.as_deref() else {
        return;
    };
    let Some(graph) = graphs.by_species.get(name) else {
        return;
    };
    match action {
        LibraryAction::NewActivity => {
            let taken = project
                .species
                .get(name)
                .map(|species| species.activities.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let new = unique_name(tr("SCR-02-08.new_name"), &taken);
            history.write(activity_edit(name, ActivityChange::Create(new)));
        }
        LibraryAction::AddActivity(activity) => {
            let kind = NodeKind::Activity(activity.clone());
            if graph.nodes.values().any(|node| node.kind == kind) {
                toasts.write(ToastRequest {
                    words: tr("MSG-005").replace("{item}", activity),
                    undo: None,
                });
            } else if let Some(from) = graph.fixed(FixedKind::Choose) {
                history.write(graph_edit(name, GraphOp::Add { kind, from }));
            }
        }
        LibraryAction::AddReaction(preset, key) => {
            let kind = NodeKind::Reaction {
                id: reaction_id(graph, key),
                reaction: preset.reaction(&Reaction::Hide),
            };
            if let Some(from) = graph.fixed(FixedKind::Threat) {
                history.write(graph_edit(name, GraphOp::Add { kind, from }));
            }
        }
        LibraryAction::AddGameAction(action) => {
            let kind = NodeKind::Reaction {
                id: reaction_id(graph, action),
                reaction: Reaction::Custom(action.clone()),
            };
            if let Some(from) = graph.fixed(FixedKind::Threat) {
                history.write(graph_edit(name, GraphOp::Add { kind, from }));
            }
        }
        LibraryAction::Import | LibraryAction::Export(_) | LibraryAction::Show(_) => {}
    }
}

// ==== Helpers ================================================================

/// An id for a new reaction of the type named by `key` (`SCR-03-05.freeze`): the
/// type's name, numbered when another reaction of the graph has it.
fn reaction_id(graph: &BrainGraph, key: &str) -> String {
    let base = key.rsplit('.').next().unwrap_or(key);
    let taken: Vec<String> = graph
        .nodes
        .values()
        .filter_map(|node| match &node.kind {
            NodeKind::Reaction { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    if !taken.iter().any(|id| id == base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or_default()
}

// ---- scenes -----------------------------------------------------------------

/// SCR-02-01 The heading of the species, with the import button.
fn species_header() -> impl Scene {
    bsn! {
        Node { align_items: AlignItems::Center }
        Children [
            @text_dim("SCR-02-01.label")
            #accSpeciesTree
            UiItem("SCR-02-01")
            Node { flex_grow: 1.0 }
            --
            @tool_button("SCR-02-04.label")
            #btnImportRon
            UiItem("SCR-02-04")
            Tooltip
            LibraryAction::Import
        ]
    }
}

/// SCR-02-05 A species of the project; a click shows its brain, and its row menu
/// joins it.
fn species_row(name: String) -> impl Scene {
    bsn! {
        @named_button(name)
        #rowSpecies
        UiItem("SCR-02-05")
        Tooltip
        Node {
            justify_content: JustifyContent::SpaceBetween,
            column_gap: px(ROW_GAP_PX),
        }
    }
}

/// SCR-02-06 The row menu of a species; for now it opens the Export dialog.
fn export_button() -> impl Scene {
    bsn! {
        @tool_button("SCR-02-06.label")
        #btnRowMenu
        UiItem("SCR-02-06")
        Tooltip
    }
}

/// SCR-02-07 The heading of the activities, with the new activity button.
fn activities_header() -> impl Scene {
    bsn! {
        Node {
            align_items: AlignItems::Center,
            margin: UiRect::top(px(GAP_PX)),
        }
        Children [
            @text_dim("SCR-02-07.label")
            #accActivityLib
            UiItem("SCR-02-07")
            Node { flex_grow: 1.0 }
            --
            @tool_button("SCR-02-08.label")
            #btnNewActivity
            UiItem("SCR-02-08")
            Tooltip
            LibraryAction::NewActivity
        ]
    }
}

/// A row of the activity library, naming the activity.
fn activity_row(name: String) -> impl Scene {
    bsn! {
        @named_button(name)
        UiItem("SCR-02-07")
        Tooltip
        Node { justify_content: JustifyContent::Start }
    }
}

/// SCR-02-26 The heading of the actions the connected game registered.
fn game_actions_header() -> impl Scene {
    bsn! {
        @text_dim("SCR-02-26.label")
        #accGameActions
        UiItem("SCR-02-26")
        Node { margin: UiRect::top(px(GAP_PX)) }
    }
}

/// SCR-02-26 An action of the connected game; a click adds a reaction running it.
fn game_action_row(name: String) -> impl Scene {
    bsn! {
        @named_button(name)
        #btnGameAction
        UiItem("SCR-02-26")
        Tooltip
        Node { justify_content: JustifyContent::Start }
    }
}

/// SCR-02-09 The heading of the reaction types.
fn reactions_header() -> impl Scene {
    bsn! {
        @text_dim("SCR-02-09.label")
        #accReactionLib
        UiItem("SCR-02-09")
        Node { margin: UiRect::top(px(GAP_PX)) }
    }
}

/// A row of the reaction library, naming the type.
fn reaction_row(key: &'static str) -> impl Scene {
    bsn! {
        @button(key, false)
        UiItem("SCR-02-09")
        Tooltip
        Node { justify_content: JustifyContent::Start }
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The buttons of the libraries carry their External Design item and a
    /// tooltip, with their words in the table.
    #[test]
    fn every_library_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(activities_header());
        assert_controls_explained(species_header());
        assert_controls_explained(export_button());
        assert_controls_explained(reaction_row("SCR-03-05.freeze"));
        assert_controls_explained(game_action_row("dash".into()));
    }

    // ---- reaction_id --------------------------------------------------------

    /// UT-135 A new reaction is named after its type, numbered when the brain
    /// already has one of that name.
    #[test]
    fn a_new_reaction_gets_a_free_id() {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let graph = super::super::model::build_graph(rabbit);
        assert_eq!(reaction_id(&graph, "SCR-03-05.freeze"), "freeze_2");
        assert_eq!(reaction_id(&graph, "SCR-03-05.charge"), "charge");
    }
}
