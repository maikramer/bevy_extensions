//! MOD-032 Following an animal live (SCR-02-11): the toolbar button steps through the
//! animals of the species shown, and the block the followed animal is running, a
//! reaction, an activity or Choose while it decides, or the step of the open
//! activity, is outlined as it runs. While the editor watches a game, the animal
//! picked in the live view is outlined instead when its species is shown.
use std::time::Duration;

use bevy::feathers::theme::{ThemeBorderColor, ThemeToken};
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::time::common_conditions::on_real_timer;
use bevy::ui_widgets::Activate;
use noetic::debug::Doing;
use noetic::noetic_core::agent::spawn_agent;

use super::BrainGraphs;
use super::camera::GraphView;
use super::model::{BrainGraph, NodeId, NodeKind};
use super::steps::StepBlock;
use super::view::{BaseBorder, GraphBlock};
use crate::app::{Area, EditorSet};
use crate::game::ConnectedGame;
use crate::i18n::tr;
use crate::inspector::agent_name;
use crate::shell::ToastRequest;
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// How often the live outline follows the animal (API-BRN-019).
const REFRESH: Duration = Duration::from_millis(250);
/// The outline of the block the followed animal is running.
const LIVE_BORDER: ThemeToken = tokens::TEXT_INPUT_Y_AXIS;

// ==== Plugin =================================================================

/// Follows the chosen animal while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (name_followed, outline_live.run_if(on_real_timer(REFRESH)))
            .in_set(EditorSet::Views)
            .run_if(in_state(Area::Brain)),
    )
    .add_observer(follow_on_click);
}

// ==== Components =============================================================

/// SCR-02-11 The button that picks the animal to follow.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FollowAnimal;

// ==== Systems ================================================================

/// Writes on the follow button who is followed, or that no one is.
fn name_followed(
    view: Res<GraphView>,
    host: Res<SimHost>,
    buttons: Query<&Children, With<FollowAnimal>>,
    mut texts: Query<&mut Text>,
) {
    let followed = view
        .followed
        .and_then(|index| host.world.agents.get(index).map(|agent| (index, agent)));
    let words = match followed {
        Some((index, agent)) => {
            tr("SCR-02-11.following").replace("{item}", &agent_name(agent, index))
        }
        None => tr("SCR-02-11.label").to_string(),
    };
    for children in &buttons {
        for &child in children {
            if let Ok(mut text) = texts.get_mut(child)
                && text.0 != words
            {
                text.0.clone_from(&words);
            }
        }
    }
}

/// API-BRN-019 Outlines the block the followed animal is running, the game's animal
/// picked in the live view first when it is of the species shown, and puts every
/// other block's outline back. The outline is an immutable component, so a change
/// inserts it again.
fn outline_live(
    mut commands: Commands,
    view: Res<GraphView>,
    host: Res<SimHost>,
    game: Res<ConnectedGame>,
    graphs: Res<BrainGraphs>,
    blocks: Query<(
        Entity,
        Option<&GraphBlock>,
        Option<&StepBlock>,
        &BaseBorder,
        &ThemeBorderColor,
    )>,
) {
    let remote = game
        .followed
        .as_ref()
        .filter(|(species, _)| view.species.as_ref() == Some(species))
        .map(|(_, doing)| doing.clone());
    let local = view
        .followed
        .and_then(|index| host.world.agents.get(index))
        .map(|agent| Doing::from(&agent.state));
    let doing = remote.or(local);
    let graph = view
        .species
        .as_deref()
        .and_then(|name| graphs.by_species.get(name));
    let live_node = doing
        .as_ref()
        .zip(graph)
        .and_then(|(doing, graph)| live_node(graph, doing));
    let live_step = doing
        .as_ref()
        .and_then(|doing| live_step(doing, view.open_activity.as_deref()));
    for (entity, block, step, BaseBorder(base), border) in &blocks {
        let live = block.is_some_and(|GraphBlock(id)| Some(*id) == live_node)
            || step.is_some_and(|StepBlock(index)| Some(*index) == live_step);
        let want = if live { LIVE_BORDER } else { base.clone() };
        if border.0 != want {
            commands.entity(entity).insert(ThemeBorderColor(want));
        }
    }
}

/// API-BRN-018 The follow button was clicked: the next animal of the species is
/// followed, then none again. With no animal of the species in the world, one is
/// born there and followed (MSG-019).
fn follow_on_click(
    activate: On<Activate>,
    buttons: Query<(), With<FollowAnimal>>,
    mut view: ResMut<GraphView>,
    mut host: ResMut<SimHost>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    if !buttons.contains(activate.entity) {
        return;
    }
    let Some(species) = view.species.clone() else {
        return;
    };
    let of_species: Vec<usize> = host
        .world
        .agents
        .iter()
        .enumerate()
        .filter(|(_, agent)| agent.species == species)
        .map(|(index, _)| index)
        .collect();
    if of_species.is_empty() {
        let seed = u64::from(host.rng.below(u32::MAX));
        let born = spawn_agent(&mut host.world, &species, Vec2::ZERO, seed);
        if let Some((index, agent)) = born.and_then(|i| host.world.agents.get(i).map(|a| (i, a))) {
            toasts.write(ToastRequest {
                words: tr("MSG-019").replace("{item}", &agent_name(agent, index)),
                undo: None,
            });
        }
        view.followed = born;
        return;
    }
    view.followed = next_followed(&of_species, view.followed);
}

// ==== Helpers ================================================================

/// The animal followed after `current`: the next of `animals`, none after the last,
/// the first after none.
fn next_followed(animals: &[usize], current: Option<usize>) -> Option<usize> {
    match current.and_then(|index| animals.iter().position(|&a| a == index)) {
        Some(at) => animals.get(at + 1).copied(),
        None => animals.first().copied(),
    }
}

/// The block of `graph` an animal `doing` this is running: its reaction, its
/// activity, or Choose while it decides.
fn live_node(graph: &BrainGraph, doing: &Doing) -> Option<NodeId> {
    graph
        .nodes
        .iter()
        .find(|(_, node)| match (&node.kind, doing) {
            (NodeKind::Reaction { id, .. }, Doing::Reacting { node }) => id == node,
            (NodeKind::Activity(name), Doing::Activity { name: act, .. }) => name == act,
            (NodeKind::Choose { .. }, Doing::Choosing) => true,
            _ => false,
        })
        .map(|(id, _)| *id)
}

/// The step of the activity `open` an animal `doing` this is running, if it is in it.
fn live_step(doing: &Doing, open: Option<&str>) -> Option<usize> {
    match doing {
        Doing::Activity { name, step } if Some(name.as_str()) == open => Some(*step),
        _ => None,
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::model::build_graph;
    use crate::project::Project;

    // ---- next_followed ------------------------------------------------------

    /// UT-140 The follow button steps through the animals of the species, then none,
    /// then the first again.
    #[test]
    fn following_steps_through_the_animals_then_none() {
        let animals = [2, 5, 7];
        assert_eq!(next_followed(&animals, None), Some(2));
        assert_eq!(next_followed(&animals, Some(5)), Some(7));
        assert_eq!(next_followed(&animals, Some(7)), None);
        assert_eq!(next_followed(&animals, Some(3)), Some(2));
    }

    // ---- live_node and live_step --------------------------------------------

    /// UT-141 The live block is the reaction or the activity the animal is in, Choose
    /// while it decides, and the step only in the activity that is open.
    #[test]
    fn the_live_block_is_what_the_animal_runs() {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let graph = build_graph(rabbit);
        let kind_of = |doing: &Doing| {
            live_node(&graph, doing)
                .and_then(|id| graph.nodes.get(&id))
                .map(|node| node.kind.clone())
        };
        let fleeing = Doing::Reacting {
            node: "flee".to_string(),
        };
        assert!(matches!(kind_of(&fleeing), Some(NodeKind::Reaction { id, .. }) if id == "flee"));
        assert!(matches!(
            kind_of(&Doing::Choosing),
            Some(NodeKind::Choose { .. })
        ));
        let grazing = Doing::Activity {
            name: "graze".to_string(),
            step: 2,
        };
        assert_eq!(
            kind_of(&grazing),
            Some(NodeKind::Activity("graze".to_string()))
        );
        assert_eq!(live_step(&grazing, Some("graze")), Some(2));
        assert_eq!(live_step(&grazing, Some("drink")), None);
    }
}
