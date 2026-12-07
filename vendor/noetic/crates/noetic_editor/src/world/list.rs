//! MOD-061 The animals of the World in the Project panel (SCR-05-19, API-WLD-017):
//! one row per animal with what it is doing, the selected one lit; a click selects.
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::common_conditions::on_real_timer;
use bevy::ui_widgets::Activate;

use crate::app::Area;
use crate::inspector::{action_label, agent_name};
use crate::project::Selection;
use crate::shell::ProjectBody;
use crate::sim_host::SimHost;
use crate::theme::{ButtonVariant, Tooltip, UiItem, button, highlight, text_dim};

// ==== Config =================================================================

/// How often the rows read the animals again.
const REFRESH: Duration = Duration::from_millis(250);
/// The space between the rows.
const ROW_GAP_PX: f32 = 2.0;

// ==== Plugin =================================================================

/// Lists the animals in the Project panel while the World area is shown.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Area::World), spawn_agent_list)
        .add_systems(
            Update,
            (sync_rows, fill_rows.run_if(on_real_timer(REFRESH)))
                .chain()
                .run_if(in_state(Area::World)),
        )
        .add_observer(select_on_click);
}

// ==== Components =============================================================

/// The column the rows go in.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AgentList;

/// The row of the animal at this index of the simulation.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AgentRow(usize);

// ==== Systems ================================================================

/// Spawns the list in the Project panel, with the World view.
fn spawn_agent_list(mut commands: Commands, body: Single<Entity, With<ProjectBody>>) {
    commands
        .spawn_scene(agent_list())
        .insert((ChildOf(*body), DespawnOnExit(Area::World)));
}

/// Keeps one row per animal, spawning them again when animals come or go.
fn sync_rows(
    mut commands: Commands,
    host: Res<SimHost>,
    list: Single<Entity, With<AgentList>>,
    rows: Query<Entity, With<AgentRow>>,
) {
    let count = host.world.agents.len();
    if rows.iter().count() == count {
        return;
    }
    for row in &rows {
        commands.entity(row).despawn();
    }
    for index in 0..count {
        commands
            .spawn_scene(agent_row())
            .insert((AgentRow(index), ChildOf(*list)));
    }
}

/// API-WLD-017 Writes each row: the animal's name and what it is doing, lit while
/// selected.
fn fill_rows(
    host: Res<SimHost>,
    selection: Res<Selection>,
    mut rows: Query<(&AgentRow, &Children, &mut ButtonVariant)>,
    mut texts: Query<&mut Text>,
) {
    for (AgentRow(index), children, mut variant) in &mut rows {
        let Some(agent) = host.world.agents.get(*index) else {
            continue;
        };
        let species = host.world.species.get(&agent.species);
        let words = format!(
            "{} · {}",
            agent_name(agent, *index),
            action_label(agent, species)
        );
        for &child in children {
            if let Ok(mut text) = texts.get_mut(child)
                && text.0 != words
            {
                text.0.clone_from(&words);
            }
        }
        let lit = highlight(selection.agent == Some(*index));
        if *variant != lit {
            *variant = lit;
        }
    }
}

/// API-WLD-014 A row was clicked: its animal is selected.
fn select_on_click(
    activate: On<Activate>,
    rows: Query<&AgentRow>,
    mut selection: ResMut<Selection>,
) {
    if let Ok(AgentRow(index)) = rows.get(activate.entity) {
        selection.agent = Some(*index);
    }
}

// ==== Helpers ================================================================

/// The list: its header, then the column of rows.
fn agent_list() -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(ROW_GAP_PX),
        }
        Children [
            @text_dim("SCR-05-19.label")
            #accAnimals
            UiItem("SCR-05-19")
            --
            AgentList
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(ROW_GAP_PX),
            }
        ]
    }
}

/// One row, its words written by `fill_rows`.
fn agent_row() -> impl Scene {
    bsn! {
        @button("SCR-05-19.row", false)
        UiItem("SCR-05-19")
        Tooltip
        Node { justify_content: JustifyContent::Start }
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- agent_row ----------------------------------------------------------

    /// UT-034 A row of the list carries its External Design item and a tooltip, with
    /// its words in the table.
    #[test]
    fn a_row_has_an_item_and_a_tooltip() {
        assert_controls_explained(agent_row());
    }
}
