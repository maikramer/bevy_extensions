//! MOD-073 The factions on the World map (FR-908): each faction drawn as a star from
//! its leader, ringed, to every member in the faction's colour, and the stance between
//! two factions as a line between their leaders, of the ally colour or the danger one.
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use noetic::noetic_core::agent::Agent;
use noetic::noetic_core::factions::{Faction, Factions, Stance, leader_of};

use super::camera::WORLD_LAYER;
use crate::app::Area;
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// The colours factions are drawn in, by id, round again past the last.
const FACTION_COLORS: [Color; 6] = [
    Color::srgb(0.95, 0.75, 0.30),
    Color::srgb(0.40, 0.70, 0.95),
    Color::srgb(0.75, 0.50, 0.90),
    Color::srgb(0.45, 0.85, 0.60),
    Color::srgb(0.95, 0.55, 0.40),
    Color::srgb(0.85, 0.85, 0.85),
];
/// The line between two allied leaders, and between two hostile ones: the danger
/// colour of the Feathers theme, as a marker only (Q8).
const ALLY_COLOR: Color = Color::srgb(0.45, 0.85, 0.60);
const HOSTILE_COLOR: Color = Color::srgb_u8(0xAB, 0x40, 0x51);
/// The ring around a leader, in metres.
const LEADER_RING_M: f32 = 1.5;

// ==== Plugin =================================================================

/// Draws the factions over the World map while it is shown.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Startup, draw_gizmos_on_the_map)
        .add_systems(Update, draw_factions.run_if(in_state(Area::World)));
}

// ==== Systems ================================================================

/// Draws the gizmos on the map's layer, where the World camera sees them.
fn draw_gizmos_on_the_map(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<DefaultGizmoConfigGroup>();
    config.render_layers = RenderLayers::layer(WORLD_LAYER);
}

/// API-WLD-018 Draws every faction of the running world as a star from its leader to
/// its members, and each stance between two factions that is not neutral as a line
/// between their leaders.
fn draw_factions(mut gizmos: Gizmos, host: Res<SimHost>) {
    let agents = &host.world.agents;
    let factions = &host.world.env.factions;
    let pos = |id: u32| agents.get(id as usize).map(|agent| agent.pos);
    let leaders: Vec<(u32, u32)> = factions
        .list
        .iter()
        .filter_map(|faction| leader(faction, agents).map(|leader| (faction.id, leader)))
        .collect();
    for faction in &factions.list {
        let color = faction_color(faction.id);
        let Some(head) = leaders
            .iter()
            .find(|(f, _)| *f == faction.id)
            .and_then(|(_, l)| pos(*l))
        else {
            continue;
        };
        gizmos.circle_2d(head, LEADER_RING_M, color);
        for member in faction.members.iter().filter_map(|&m| pos(m)) {
            gizmos.line_2d(head, member, color);
        }
    }
    for (a, b, stance) in stance_lines(factions, &leaders) {
        let (Some(from), Some(to)) = (pos(a), pos(b)) else {
            continue;
        };
        let color = match stance {
            Stance::Ally => ALLY_COLOR,
            Stance::Hostile => HOSTILE_COLOR,
            Stance::Neutral => continue,
        };
        gizmos.line_2d(from, to, color);
    }
}

// ==== Helpers ================================================================

/// The leader of `faction` among `agents`, whose index is their id in the editor.
fn leader(faction: &Faction, agents: &[Agent]) -> Option<u32> {
    let trust = |a: u32, b: u32| {
        agents
            .get(a as usize)
            .and_then(|agent| agent.social.known.get(&b))
            .map_or(0.0, |relation| relation.trust)
    };
    leader_of(&faction.members, &trust)
}

/// Every two factions as their two leaders and the stance between them.
fn stance_lines(factions: &Factions, leaders: &[(u32, u32)]) -> Vec<(u32, u32, Stance)> {
    let mut lines = Vec::new();
    for (i, &(fa, la)) in leaders.iter().enumerate() {
        for &(fb, lb) in leaders.iter().skip(i + 1) {
            lines.push((la, lb, factions.stance(fa, fb)));
        }
    }
    lines
}

/// The colour of faction `id`.
fn faction_color(id: u32) -> Color {
    FACTION_COLORS
        .get(id as usize % FACTION_COLORS.len())
        .copied()
        .unwrap_or(Color::WHITE)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// UT-247 Each two factions give one line between their leaders with the stance
    /// between them, the one the game forced first.
    #[test]
    fn two_factions_give_a_stance_line_between_their_leaders() {
        let mut factions = Factions::default();
        for id in [0, 1, 2] {
            factions.list.push(Faction {
                id,
                ..Faction::default()
            });
        }
        factions.force(0, 1, Some(Stance::Hostile));
        let lines = stance_lines(&factions, &[(0, 10), (1, 11), (2, 12)]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], (10, 11, Stance::Hostile));
        assert_ne!(faction_color(0), faction_color(1));
    }
}
