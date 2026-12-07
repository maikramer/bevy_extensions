//! MOD-070 SCR-13-15 Whom a human knows and what it thinks of them (FR-902, FR-907,
//! FR-910): its faction with its leader, members, stances and reputation (FR-908),
//! each other it has met with its trust and hostility, its opinion of the player, and
//! how shaken it is by what it did. Shown only for a social species.
use bevy::prelude::*;
use noetic::noetic_core::agent::Agent;
use noetic::noetic_core::factions::{Stance, leader_of, reputation};
use noetic::noetic_core::model::{Need, Species};
use noetic::noetic_core::relations::{Act, Relation};
use noetic::noetic_core::world::SimWorld;

use super::{spawn_heading, spawn_text};
use crate::i18n::tr;
use crate::inspector::agent_name;

// ==== Key ====================================================================

/// What the card shows, to know when to build it again: each known other with its
/// trust and hostility in whole points, the player's, the distress and the acts.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RelationsKey {
    faction: Option<FactionKey>,
    known: Vec<(u32, i32, i32)>,
    player: (i32, i32),
    distress: i32,
    acts: Vec<(Act, u32)>,
}

/// The faction part of the card: its name, way of life, leader, members, the stance with each
/// other faction by name, and the player's reputation with it in whole points.
#[derive(Debug, Clone, PartialEq)]
struct FactionKey {
    name: String,
    way: Option<String>,
    leader: Option<u32>,
    members: Vec<u32>,
    stances: Vec<(String, Stance)>,
    reputation: (i32, i32),
}

impl RelationsKey {
    /// The key of `agent` of `species` in `world`; `None` for a species that is not
    /// social.
    pub(super) fn of(agent: &Agent, species: Option<&Species>, world: &SimWorld) -> Option<Self> {
        species.and_then(|species| species.social.as_ref())?;
        let social = &agent.social;
        let factions = &world.env.factions;
        let faction = social
            .faction
            .and_then(|id| factions.list.iter().find(|f| f.id == id));
        let trust = |a: u32, b: u32| {
            world
                .agents
                .get(a as usize)
                .and_then(|x| x.social.known.get(&b))
                .map_or(0.0, |r| r.trust)
        };
        let faction = faction.map(|f| FactionKey {
            name: f.name.clone(),
            way: f.way.clone(),
            leader: leader_of(&f.members, &trust),
            members: f.members.clone(),
            stances: factions
                .list
                .iter()
                .filter(|other| other.id != f.id)
                .map(|other| (other.name.clone(), factions.stance(f.id, other.id)))
                .collect(),
            reputation: points(&reputation(f, &world.agents)),
        });
        Some(RelationsKey {
            faction,
            known: social
                .known
                .iter()
                .map(|(&id, relation)| {
                    let (trust, hostility) = points(relation);
                    (id, trust, hostility)
                })
                .collect(),
            player: points(&social.player),
            distress: whole(agent.needs[Need::Distress]),
            acts: social.acts.iter().map(|(&act, &n)| (act, n)).collect(),
        })
    }
}

// ==== Systems ================================================================

/// SCR-13-15 Spawns the relations card of `agent` under `root`, naming the others
/// after the animals of `world`; nothing for a species that is not social.
pub(super) fn spawn_relations(
    commands: &mut Commands,
    root: Entity,
    agent: &Agent,
    species: Option<&Species>,
    world: &SimWorld,
) {
    let Some(key) = RelationsKey::of(agent, species, world) else {
        return;
    };
    spawn_heading(commands, root, "SCR-13-15.label");
    for line in relation_lines(&key, &world.agents) {
        spawn_text(commands, root, line);
    }
}

// ==== Helpers ================================================================

/// The lines the card shows of `key`: one per known other, by its name in `world`,
/// or that it knows nobody yet, then the player and the distress with the acts.
fn relation_lines(key: &RelationsKey, world: &[Agent]) -> Vec<String> {
    let opinion = |words: &str, name: &str, (trust, hostility): (i32, i32)| {
        tr(words)
            .replace("{name}", name)
            .replace("{trust}", &trust.to_string())
            .replace("{hostility}", &hostility.to_string())
    };
    let name_of = |id: u32| {
        let index = id as usize;
        world
            .get(index)
            .map_or_else(|| id.to_string(), |other| agent_name(other, index))
    };
    let mut lines = Vec::new();
    match &key.faction {
        Some(faction) => {
            let leader = faction.leader.map(name_of).unwrap_or_default();
            lines.push(
                tr("SCR-13-15.faction")
                    .replace("{faction}", &faction.name)
                    .replace(
                        "{way}",
                        faction.way.as_deref().unwrap_or(tr("SCR-13-15.settling")),
                    )
                    .replace("{leader}", &leader)
                    .replace("{n}", &faction.members.len().to_string()),
            );
            for (other, stance) in &faction.stances {
                let words = match stance {
                    Stance::Ally => "SCR-13-15.ally",
                    Stance::Neutral => "SCR-13-15.neutral",
                    Stance::Hostile => "SCR-13-15.hostile",
                };
                lines.push(tr(words).replace("{faction}", other));
            }
            lines.push(opinion(
                "SCR-13-15.reputation",
                &faction.name,
                faction.reputation,
            ));
        }
        None => lines.push(tr("SCR-13-15.no_faction").to_string()),
    }
    for &(id, trust, hostility) in &key.known {
        let name = name_of(id);
        lines.push(opinion("SCR-13-15.known", &name, (trust, hostility)));
    }
    if key.known.is_empty() {
        lines.push(tr("SCR-13-15.nobody").to_string());
    }
    lines.push(opinion("SCR-13-15.player", "", key.player));
    let count = |act| {
        key.acts
            .iter()
            .find(|(a, _)| *a == act)
            .map_or(0, |(_, n)| *n)
    };
    lines.push(
        tr("SCR-13-15.distress")
            .replace("{distress}", &key.distress.to_string())
            .replace("{killed}", &count(Act::Killed).to_string())
            .replace("{hurt}", &count(Act::HurtFriend).to_string()),
    );
    lines
}

/// A relation's trust and hostility in whole points.
fn points(relation: &Relation) -> (i32, i32) {
    (whole(relation.trust), whole(relation.hostility))
}

/// A value of 0–100 in whole points.
fn whole(value: f32) -> i32 {
    // a value within 0–100, so the round fits an i32
    value.round() as i32
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use noetic::noetic_core::factions::Faction;
    use noetic::noetic_core::model::SocialSpec;
    use noetic::noetic_core::world::{Clock, Env};

    use super::*;

    /// UT-232 The card lists the faction or its lack, every other the human knows with
    /// its opinion, the player and the distress, and shows nothing for a species that
    /// is not social.
    #[test]
    fn the_card_lists_the_circle_of_a_social_species_only() {
        let human = Species {
            social: Some(SocialSpec::default()),
            ..Species::default()
        };
        let mut agent = Agent::new("human", 1, Vec2::ZERO);
        agent.social.known.insert(
            1,
            Relation {
                trust: 40.4,
                hostility: 0.0,
            },
        );
        let mut world = SimWorld {
            env: Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            }),
            agents: vec![agent.clone(), Agent::new("human", 2, Vec2::ZERO)],
            species: BTreeMap::new(),
        };
        let Some(key) = RelationsKey::of(&agent, Some(&human), &world) else {
            panic!("a human has relations");
        };
        let lines = relation_lines(&key, &world.agents);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[1].contains("40"), "{lines:?}");
        assert_eq!(
            RelationsKey::of(&agent, Some(&Species::default()), &world),
            None
        );
        world.env.factions.list.push(Faction {
            id: 0,
            name: "Faction 1".into(),
            members: vec![0, 1],
            ..Faction::default()
        });
        agent.social.faction = Some(0);
        let Some(key) = RelationsKey::of(&agent, Some(&human), &world) else {
            panic!("a human has relations");
        };
        let lines = relation_lines(&key, &world.agents);
        assert!(lines[0].contains("Faction 1"), "{lines:?}");
    }
}
