//! MOD-037 The animal inspector (SCR-06), in the Details panel while an animal of the
//! World is selected: its name, what it is doing, and its needs and fear as bars,
//! refreshed four times a second.
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::common_conditions::on_real_timer;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::agent::{Agent, AgentState};
use noetic::noetic_core::model::{Need, Species};

use crate::app::{Area, EditorSet};
use crate::i18n::tr;
use crate::project::Selection;
use crate::shell::DetailsBody;
use crate::sim_host::SimHost;
use crate::theme::{
    Tooltip, UiItem, button, meter, readout, set_meter, text, text_dim, tool_button,
};

// ==== Config =================================================================

/// How often the inspector reads the animal again (API-DBG-001).
const REFRESH: Duration = Duration::from_millis(250);
/// The space between the parts of the inspector, and the width of a bar's name.
const GAP_PX: f32 = 6.0;
const BAR_LABEL_W_PX: f32 = 70.0;
/// The top of a need's scale.
const NEED_MAX: f32 = 100.0;

// ==== Plugin =================================================================

/// Builds the inspector in the Details panel and keeps it on the selected animal.
pub(super) fn plugin(app: &mut App) {
    app.add_message::<LocateAgent>()
        // the Details panel is spawned in Startup, so it is there to fill in PostStartup
        .add_systems(PostStartup, spawn_inspector)
        .add_systems(
            Update,
            (
                show_inspector,
                fill_inspector.run_if(on_real_timer(REFRESH)),
            )
                .chain()
                .in_set(EditorSet::Views),
        )
        .add_observer(act_on_click);
}

// ==== Events =================================================================

/// Asks the World camera to show the animal at this index (API-DBG-003).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocateAgent(pub usize);

// ==== Components =============================================================

/// The root of the inspector, shown only while an animal is selected in the World.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct InspectorRoot;

/// SCR-06-01 The name and species of the animal.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AnimalHeader;

/// SCR-06-05 What the animal is doing now.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CurrentAction;

/// SCR-06-02, SCR-06-03 A button of the inspector.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum InspectorAction {
    #[default]
    Locate,
    Deselect,
}

/// SCR-06-07 A bar of the inspector: the value it shows.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Meter(Gauge);

/// A value the inspector shows as a bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Gauge {
    #[default]
    Hunger,
    Thirst,
    Fatigue,
    Fear,
    Safety,
}

impl Gauge {
    /// The value of this gauge for `agent`, from 0 to 1.
    fn of(self, agent: &Agent) -> f32 {
        let value = match self {
            Gauge::Hunger => agent.needs[Need::Hunger],
            Gauge::Thirst => agent.needs[Need::Thirst],
            Gauge::Fatigue => agent.needs[Need::Fatigue],
            Gauge::Fear => agent.fear,
            Gauge::Safety => agent.needs[Need::Safety],
        };
        (value / NEED_MAX).clamp(0.0, 1.0)
    }
}

// ==== Systems ================================================================

/// Spawns the inspector, hidden, in the Details panel.
fn spawn_inspector(mut commands: Commands, details: Single<Entity, With<DetailsBody>>) {
    commands.spawn_scene(inspector()).insert(ChildOf(*details));
}

/// Shows the inspector while an animal of the World is selected, and hides it
/// otherwise.
fn show_inspector(
    area: Res<State<Area>>,
    selection: Res<Selection>,
    host: Res<SimHost>,
    mut root: Single<&mut Node, With<InspectorRoot>>,
) {
    let selected = selection
        .agent
        .is_some_and(|index| index < host.world.agents.len());
    let display = if selected && *area.get() == Area::World {
        Display::Flex
    } else {
        Display::None
    };
    if root.display != display {
        root.display = display;
    }
}

/// API-DBG-001 Reads the selected animal into the inspector: its name, its action and
/// its bars.
fn fill_inspector(
    selection: Res<Selection>,
    host: Res<SimHost>,
    mut header: Single<&mut Text, (With<AnimalHeader>, Without<CurrentAction>)>,
    mut action: Single<&mut Text, (With<CurrentAction>, Without<AnimalHeader>)>,
    gauges: Query<(&Meter, &Children)>,
    mut fills: Query<&mut Node>,
) {
    let Some((index, agent)) = selection
        .agent
        .and_then(|index| host.world.agents.get(index).map(|agent| (index, agent)))
    else {
        return;
    };
    let species = host.world.species.get(&agent.species);
    header.0 = format!("{} · {}", agent_name(agent, index), agent.species);
    action.0 = action_label(agent, species);
    for (Meter(gauge), children) in &gauges {
        for &child in children {
            if let Ok(mut fill) = fills.get_mut(child) {
                set_meter(&mut fill, gauge.of(agent));
            }
        }
    }
}

/// API-DBG-003, API-DBG-004 An inspector button was clicked: the World camera shows
/// the animal, or the selection clears.
fn act_on_click(
    activate: On<Activate>,
    actions: Query<&InspectorAction>,
    mut selection: ResMut<Selection>,
    mut locate: MessageWriter<LocateAgent>,
) {
    match actions.get(activate.entity) {
        Ok(InspectorAction::Locate) => {
            if let Some(index) = selection.agent {
                locate.write(LocateAgent(index));
            }
        }
        Ok(InspectorAction::Deselect) => selection.agent = None,
        Err(_) => {}
    }
}

// ==== Helpers ================================================================

/// The name an animal goes by in the editor: the one the user gave it (API-IND-009),
/// or else its species and its place in the world, counted from 1.
pub(crate) fn agent_name(agent: &Agent, index: usize) -> String {
    if let Some(name) = &agent.name {
        return name.clone();
    }
    let mut chars = agent.species.chars();
    let species = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect::<String>())
        .unwrap_or_default();
    format!("{species} {}", index + 1)
}

/// SCR-06-05 What an animal is doing, in a few words: the reaction it is in, the
/// activity and the step it is at, that it is choosing what to do, or that it died.
pub(crate) fn action_label(agent: &Agent, species: Option<&Species>) -> String {
    match &agent.state {
        AgentState::Choosing => tr("SCR-06-05.choosing").to_string(),
        AgentState::Dead => tr("SCR-06-05.dead").to_string(),
        AgentState::Reacting { node, .. } => node.clone(),
        AgentState::InActivity { act, step, .. } => {
            let step = species
                .and_then(|species| species.activities.get(act))
                .and_then(|activity| activity.steps.get(*step))
                .map(|step| format!("{:?}", step.do_));
            match step {
                Some(step) => format!("{act} · {step}"),
                None => act.clone(),
            }
        }
    }
}

// ---- scenes -----------------------------------------------------------------

/// The inspector: the header with its buttons, the action, then the bars.
fn inspector() -> impl Scene {
    bsn! {
        #pnlInspector
        InspectorRoot
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Column,
            row_gap: px(GAP_PX),
        }
        Children [
            Node {
                align_items: AlignItems::Center,
                column_gap: px(GAP_PX),
            }
            Children [
                @readout()
                #lblAnimalHeader
                UiItem("SCR-06-01")
                AnimalHeader
                Node { flex_grow: 1.0 }
                --
                @tool_button("SCR-06-03.label")
                #btnDeselect
                UiItem("SCR-06-03")
                Tooltip
                InspectorAction::Deselect
            ]
            --
            @button("SCR-06-02.label", false)
            #btnLocate
            UiItem("SCR-06-02")
            Tooltip
            InspectorAction::Locate
            --
            @readout()
            #lblCurrentAction
            UiItem("SCR-06-05")
            CurrentAction
            --
            @text_dim("SCR-06-07.label")
            #barNeeds
            UiItem("SCR-06-07")
            --
            @gauge_row("SCR-06-07.hunger", Gauge::Hunger)
            --
            @gauge_row("SCR-06-07.thirst", Gauge::Thirst)
            --
            @gauge_row("SCR-06-07.fatigue", Gauge::Fatigue)
            --
            @gauge_row("SCR-06-07.fear", Gauge::Fear)
            --
            @gauge_row("SCR-06-07.safety", Gauge::Safety)
        ]
    }
}

/// One bar of the inspector: its name, then the bar.
fn gauge_row(key: &'static str, gauge: Gauge) -> impl Scene {
    bsn! {
        Node {
            align_items: AlignItems::Center,
            column_gap: px(GAP_PX),
        }
        Children [
            @text(key)
            Node { width: px(BAR_LABEL_W_PX) }
            --
            @meter()
            Meter({gauge})
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;
    use crate::sim_host::world_from;

    // ---- action_label and agent_name ----------------------------------------

    /// UT-112 The action follows the state: the reaction while reacting, the activity
    /// and its step while in one, choosing otherwise; and animals are named after
    /// their species and place.
    #[test]
    fn the_action_follows_the_state() {
        let world = world_from(&Project::new());
        let Some(agent) = world.agents.iter().find(|a| a.species == "rabbit") else {
            panic!("the new project has rabbits");
        };
        let species = world.species.get(&agent.species);
        let mut agent = agent.clone();
        assert_eq!(agent_name(&agent, 1), "Rabbit 2");
        agent.state = AgentState::Choosing;
        assert_eq!(action_label(&agent, species), tr("SCR-06-05.choosing"));
        agent.state = AgentState::Reacting {
            node: "flee".to_string(),
            t_left: 1.0,
        };
        assert_eq!(action_label(&agent, species), "flee");
        agent.state = AgentState::InActivity {
            act: "graze".to_string(),
            step: 0,
            t_left: 1.0,
        };
        assert!(action_label(&agent, species).starts_with("graze · "));
    }
}
