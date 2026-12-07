//! MOD-071 Factions (FR-903, FR-904, FR-906, FR-907): the groups that grow out of the
//! relations of a social species. Humans who trust one another form a faction, one
//! that stops trusting its leader leaves it, two whose leaders trust each other merge,
//! and the stance between two factions follows what their members think of each other
//! unless the game sets it. Leaders are derived, never stored, and every change follows
//! from the relations in id order, so the same world always gives the same factions.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, AgentState};
use crate::model::{Need, Outsiders, Species, Way, WayWhen};
use crate::relations::{Act, Relation};

// ==== Config =================================================================

/// The trust two humans must have in each other to form or join a faction.
const FORM_TRUST: f32 = 40.0;
/// The trust in its leader below which a member leaves.
const LEAVE_TRUST: f32 = 15.0;
/// The trust two leaders must have in each other for their factions to merge.
const MERGE_TRUST: f32 = 70.0;
/// The mean opinion (trust − hostility) between two factions past which they are
/// allies, and below whose negative they are hostile.
const STANCE_LINE: f32 = 30.0;
/// How often a settled faction looks at its way of life again, in game hours.
const REVIEW_H: f32 = 24.0;

// ==== Factions ===============================================================

/// TYP-30 One faction: its id, its name and its members in id order (FR-903).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Faction {
    pub id: u32,
    pub name: String,
    pub members: Vec<u32>,
    /// How long it has lasted, in game hours.
    #[serde(default)]
    pub age_h: f32,
    /// The way of life it took up once settled (FR-911), and the age it next looks
    /// at its way again.
    #[serde(default)]
    pub way: Option<String>,
    #[serde(default)]
    pub review_h: f32,
}

/// TYP-30 What one faction is to another (FR-906).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Stance {
    Ally,
    #[default]
    Neutral,
    Hostile,
}

/// TYP-30 Every faction of the world, the stance between each two (lower id first),
/// the stances the game set, which win over the derived ones, and the next id.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Factions {
    pub list: Vec<Faction>,
    pub stances: BTreeMap<(u32, u32), Stance>,
    pub forced: BTreeMap<(u32, u32), Stance>,
    pub next_id: u32,
}

impl Factions {
    /// The faction `member` belongs to.
    pub fn of(&self, member: u32) -> Option<&Faction> {
        self.list.iter().find(|f| f.members.contains(&member))
    }

    /// API-COR-030 What faction `a` is to faction `b`: the stance the game set, or
    /// the derived one; `Ally` to itself.
    pub fn stance(&self, a: u32, b: u32) -> Stance {
        if a == b {
            return Stance::Ally;
        }
        let key = (a.min(b), a.max(b));
        self.forced
            .get(&key)
            .or_else(|| self.stances.get(&key))
            .copied()
            .unwrap_or_default()
    }

    /// API-COR-030 Sets what factions `a` and `b` are to each other whatever their
    /// members think, as a scripted war or alliance (FR-906); `None` lets the members
    /// decide again.
    pub fn force(&mut self, a: u32, b: u32, stance: Option<Stance>) {
        let key = (a.min(b), a.max(b));
        match stance {
            Some(stance) => self.forced.insert(key, stance),
            None => self.forced.remove(&key),
        };
    }
}

// ==== Systems ================================================================

/// API-COR-030 Updates the factions from the relations of the living members of social
/// species (ALG-16): members that lost trust in their leader leave, factions whose
/// leaders trust each other merge, humans with no faction join one they trust or form
/// one with those who trust them back, factions of fewer than two dissolve, and the
/// stances follow; each human's `social.faction` then says where it belongs.
pub fn update_factions(
    factions: &mut Factions,
    agents: &mut [Agent],
    table: &BTreeMap<String, Species>,
    delta_hours: f32,
) {
    let social: BTreeMap<u32, &Agent> = agents
        .iter()
        .filter(|a| a.state != AgentState::Dead)
        .filter(|a| table.get(&a.species).is_some_and(|s| s.social.is_some()))
        .map(|a| (a.id, a))
        .collect();
    let trust = |a: u32, b: u32| {
        social
            .get(&a)
            .and_then(|agent| agent.social.known.get(&b))
            .map_or(0.0, |r| r.trust)
    };
    let mutual = |a: u32, b: u32| {
        social
            .get(&a)
            .zip(social.get(&b))
            .is_some_and(|(x, y)| x.species == y.species)
            && trust(a, b) >= FORM_TRUST
            && trust(b, a) >= FORM_TRUST
    };
    // the living, social members only; leavers drop out
    for faction in &mut factions.list {
        faction.members.retain(|m| social.contains_key(m));
        if let Some(leader) = leader_of(&faction.members, &trust) {
            faction
                .members
                .retain(|&m| m == leader || trust(m, leader) >= LEAVE_TRUST);
        }
    }
    merge(factions, &trust);
    let mut placed: BTreeSet<u32> = factions
        .list
        .iter()
        .flat_map(|f| f.members.clone())
        .collect();
    for &id in social.keys() {
        if placed.contains(&id) {
            continue;
        }
        let joined = factions
            .list
            .iter_mut()
            .filter(|f| f.members.iter().any(|&m| mutual(id, m)))
            .max_by(|a, b| {
                let warmth = |f: &Faction| f.members.iter().map(|&m| trust(id, m)).sum::<f32>();
                warmth(a).total_cmp(&warmth(b)).then(b.id.cmp(&a.id))
            });
        if let Some(faction) = joined {
            faction.members.push(id);
            faction.members.sort_unstable();
            placed.insert(id);
            continue;
        }
        let mut group = vec![id];
        for &other in social.keys() {
            if other != id && !placed.contains(&other) && group.iter().any(|&g| mutual(g, other)) {
                group.push(other);
            }
        }
        if group.len() >= 2 {
            group.sort_unstable();
            placed.extend(group.iter().copied());
            let id = factions.next_id;
            factions.next_id += 1;
            factions.list.push(Faction {
                id,
                name: format!("Faction {}", id + 1),
                members: group,
                age_h: 0.0,
                way: None,
                review_h: 0.0,
            });
        }
    }
    factions.list.retain(|f| f.members.len() >= 2);
    for faction in &mut factions.list {
        faction.age_h += delta_hours;
        let spec = faction
            .members
            .first()
            .and_then(|m| social.get(m))
            .and_then(|a| table.get(&a.species))
            .and_then(|s| s.social.as_ref());
        let Some(spec) = spec else {
            continue;
        };
        if faction.age_h >= spec.settle_h && faction.age_h >= faction.review_h {
            let lived = measures(faction, &social);
            faction.way = spec
                .ways
                .iter()
                .find(|way| fits(&way.when, lived))
                .map(|way| way.name.clone());
            faction.review_h = faction.age_h + REVIEW_H;
        }
    }
    derive_stances(factions, &social, table);
    for agent in agents.iter_mut() {
        let faction = factions.of(agent.id);
        agent.social.faction = faction.map(|f| f.id);
        agent.social.way = faction.and_then(|f| f.way.clone());
    }
}

/// API-COR-030 The way of life `species` holds under `name`.
pub fn way_named<'a>(species: &'a Species, name: Option<&str>) -> Option<&'a Way> {
    let name = name?;
    species
        .social
        .as_ref()?
        .ways
        .iter()
        .find(|way| way.name == name)
}

/// API-COR-030 The leader of a faction of `members`: the member the others trust most
/// in all, the lowest id on a tie (FR-903).
pub fn leader_of(members: &[u32], trust: &dyn Fn(u32, u32) -> f32) -> Option<u32> {
    members
        .iter()
        .map(|&m| {
            let trusted: f32 = members
                .iter()
                .filter(|&&o| o != m)
                .map(|&o| trust(o, m))
                .sum();
            (m, trusted)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(m, _)| m)
}

/// API-COR-030 What the members of `faction` think of the player on average, its
/// reputation with that faction (FR-907).
pub fn reputation(faction: &Faction, agents: &[Agent]) -> Relation {
    let members: Vec<&Agent> = agents
        .iter()
        .filter(|a| faction.members.contains(&a.id))
        .collect();
    let n = members.len().max(1) as f32;
    Relation {
        trust: members.iter().map(|a| a.social.player.trust).sum::<f32>() / n,
        hostility: members
            .iter()
            .map(|a| a.social.player.hostility)
            .sum::<f32>()
            / n,
    }
}

// ==== Helpers ================================================================

/// Merges every two factions whose leaders trust each other past `MERGE_TRUST` into
/// the one with the lower id.
fn merge(factions: &mut Factions, trust: &dyn Fn(u32, u32) -> f32) {
    loop {
        let leaders: Vec<(usize, u32)> = factions
            .list
            .iter()
            .enumerate()
            .filter_map(|(i, f)| leader_of(&f.members, trust).map(|l| (i, l)))
            .collect();
        let pair = leaders.iter().find_map(|&(i, a)| {
            leaders
                .iter()
                .find(|&&(j, b)| j > i && trust(a, b) >= MERGE_TRUST && trust(b, a) >= MERGE_TRUST)
                .map(|&(j, _)| (i, j))
        });
        let Some((keep, gone)) = pair else {
            return;
        };
        let moved = factions.list.remove(gone).members;
        if let Some(faction) = factions.list.get_mut(keep) {
            faction.members.extend(moved);
            faction.members.sort_unstable();
        }
    }
}

/// What a faction lived through (FR-911): scarcity, the members' mean hunger and lack
/// of resources; violence, kills per member; openness, their mean opinion of the
/// outsiders they know.
fn measures(faction: &Faction, social: &BTreeMap<u32, &Agent>) -> (f32, f32, f32) {
    let members: Vec<&Agent> = faction
        .members
        .iter()
        .filter_map(|m| social.get(m).copied())
        .collect();
    let n = members.len().max(1) as f32;
    let scarcity = members
        .iter()
        .map(|a| (a.needs[Need::Hunger] + a.needs[Need::Resources]) / 2.0)
        .sum::<f32>()
        / n;
    let kills: u32 = members
        .iter()
        .map(|a| a.social.acts.get(&Act::Killed).copied().unwrap_or(0))
        .sum();
    let opinions: Vec<f32> = members
        .iter()
        .flat_map(|a| {
            a.social
                .known
                .iter()
                .filter(|(id, _)| !faction.members.contains(id))
                .map(|(_, r)| r.trust - r.hostility)
        })
        .collect();
    let openness = opinions.iter().sum::<f32>() / opinions.len().max(1) as f32;
    (scarcity, kills as f32 / n, openness)
}

/// Whether what a faction lived through falls within `when`.
fn fits(when: &WayWhen, (scarcity, violence, openness): (f32, f32, f32)) -> bool {
    (when.min_scarcity..=when.max_scarcity).contains(&scarcity)
        && (when.min_violence..=when.max_violence).contains(&violence)
        && (when.min_openness..=when.max_openness).contains(&openness)
}

/// The stance between every two factions from the mean opinion (trust − hostility)
/// of the members of each toward the members of the other they know; hostile when
/// either one's way of life attacks outsiders.
fn derive_stances(
    factions: &mut Factions,
    social: &BTreeMap<u32, &Agent>,
    table: &BTreeMap<String, Species>,
) {
    let attacks = |f: &Faction| {
        let species = f
            .members
            .first()
            .and_then(|m| social.get(m))
            .and_then(|a| table.get(&a.species));
        species
            .and_then(|s| way_named(s, f.way.as_deref()))
            .is_some_and(|way| way.outsiders == Outsiders::Attack)
    };
    let attackers: BTreeSet<u32> = factions
        .list
        .iter()
        .filter(|f| attacks(f))
        .map(|f| f.id)
        .collect();
    factions.stances.clear();
    let ids: Vec<(u32, Vec<u32>)> = factions
        .list
        .iter()
        .map(|f| (f.id, f.members.clone()))
        .collect();
    for (i, (a, members_a)) in ids.iter().enumerate() {
        for (b, members_b) in ids.iter().skip(i + 1) {
            let mut sum = 0.0;
            let mut count = 0.0;
            for (from, to) in [(members_a, members_b), (members_b, members_a)] {
                for m in from {
                    for o in to {
                        if let Some(r) = social.get(m).and_then(|x| x.social.known.get(o)) {
                            sum += r.trust - r.hostility;
                            count += 1.0;
                        }
                    }
                }
            }
            let mean = if count > 0.0 { sum / count } else { 0.0 };
            let stance = if attackers.contains(a) || attackers.contains(b) {
                Stance::Hostile
            } else if mean > STANCE_LINE {
                Stance::Ally
            } else if mean < -STANCE_LINE {
                Stance::Hostile
            } else {
                Stance::Neutral
            };
            factions
                .stances
                .insert(((*a).min(*b), (*a).max(*b)), stance);
        }
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::model::SocialSpec;

    /// Six humans of a social species, ids 0–5.
    fn people() -> (Vec<Agent>, BTreeMap<String, Species>) {
        let species = Species {
            species: "human".into(),
            social: Some(SocialSpec::default()),
            ..Species::default()
        };
        let agents = (0..6)
            .map(|id| {
                let mut a = Agent::new("human", u64::from(id), Vec2::ZERO);
                a.id = id;
                a
            })
            .collect();
        (agents, BTreeMap::from([("human".to_string(), species)]))
    }

    /// Sets how much `a` trusts `b`, and how hostile it is.
    fn think(agents: &mut [Agent], a: u32, b: u32, trust: f32, hostility: f32) {
        agents[a as usize]
            .social
            .known
            .insert(b, Relation { trust, hostility });
    }

    // ---- update_factions ----------------------------------------------------

    /// UT-233 Humans who trust one another form a faction whose leader is the one
    /// trusted most, a member that stops trusting the leader leaves, and a lone
    /// member dissolves the faction.
    #[test]
    fn trust_forms_a_faction_and_its_loss_breaks_it() {
        let (mut agents, table) = people();
        for (a, b) in [(0, 1), (1, 0), (1, 2), (2, 1), (0, 2), (2, 0)] {
            think(&mut agents, a, b, 60.0, 0.0);
        }
        think(&mut agents, 0, 1, 90.0, 0.0);
        think(&mut agents, 2, 1, 90.0, 0.0);
        let mut factions = Factions::default();
        update_factions(&mut factions, &mut agents, &table, 0.0);
        assert_eq!(factions.list.len(), 1);
        assert_eq!(factions.list[0].members, [0, 1, 2]);
        let trust = |a: u32, b: u32| {
            agents[a as usize]
                .social
                .known
                .get(&b)
                .map_or(0.0, |r| r.trust)
        };
        assert_eq!(leader_of(&factions.list[0].members, &trust), Some(1));
        assert_eq!(agents[2].social.faction, Some(factions.list[0].id));
        for (a, b) in [(0, 1), (1, 0), (1, 2), (2, 1), (0, 2), (2, 0)] {
            think(&mut agents, a, b, 0.0, 0.0);
        }
        update_factions(&mut factions, &mut agents, &table, 0.0);
        assert!(factions.list.is_empty(), "{factions:?}");
        assert_eq!(agents[1].social.faction, None);
    }

    /// UT-234 Two factions whose leaders trust each other merge, and the stance
    /// between two factions follows what their members think unless the game set it.
    #[test]
    fn leaders_merge_and_members_set_the_stance() {
        let (mut agents, table) = people();
        for (a, b) in [(0, 1), (1, 0), (2, 3), (3, 2), (4, 5), (5, 4)] {
            think(&mut agents, a, b, 60.0, 0.0);
        }
        think(&mut agents, 0, 2, 0.0, 90.0);
        let mut factions = Factions::default();
        update_factions(&mut factions, &mut agents, &table, 0.0);
        assert_eq!(factions.list.len(), 3);
        let (f01, f23) = (factions.list[0].id, factions.list[1].id);
        assert_eq!(factions.stance(f01, f23), Stance::Hostile);
        factions.force(f01, f23, Some(Stance::Ally));
        assert_eq!(factions.stance(f23, f01), Stance::Ally);
        think(&mut agents, 0, 4, 80.0, 0.0);
        think(&mut agents, 4, 0, 80.0, 0.0);
        update_factions(&mut factions, &mut agents, &table, 0.0);
        assert_eq!(factions.list.len(), 2);
        assert_eq!(factions.of(5).map(|f| f.id), Some(f01));
    }

    /// UT-236 A faction takes up the first way of life that fits once it has lasted
    /// `settle_h`, not before, and a way that attacks outsiders makes every other
    /// faction hostile.
    #[test]
    fn a_settled_faction_takes_up_a_way_of_life() {
        let (mut agents, mut table) = people();
        if let Some(social) = table.get_mut("human").and_then(|s| s.social.as_mut()) {
            social.settle_h = 10.0;
            social.ways = vec![
                Way {
                    name: "raiders".into(),
                    when: WayWhen {
                        min_scarcity: 50.0,
                        ..WayWhen::default()
                    },
                    outsiders: Outsiders::Attack,
                    talks: true,
                    eats_kills: false,
                    shake: 0.5,
                },
                Way {
                    name: "neutrals".into(),
                    when: WayWhen::default(),
                    outsiders: Outsiders::AsTheyAre,
                    talks: true,
                    eats_kills: false,
                    shake: 1.0,
                },
            ];
        }
        for (a, b) in [(0, 1), (1, 0), (2, 3), (3, 2)] {
            think(&mut agents, a, b, 60.0, 0.0);
        }
        for member in [0, 1] {
            agents[member].needs[Need::Hunger] = 90.0;
            agents[member].needs[Need::Resources] = 90.0;
        }
        let mut factions = Factions::default();
        update_factions(&mut factions, &mut agents, &table, 5.0);
        assert!(factions.list.iter().all(|f| f.way.is_none()));
        update_factions(&mut factions, &mut agents, &table, 6.0);
        let ways: Vec<_> = factions.list.iter().map(|f| f.way.clone()).collect();
        assert_eq!(ways, [Some("raiders".into()), Some("neutrals".into())]);
        assert_eq!(agents[0].social.way.as_deref(), Some("raiders"));
        let (a, b) = (factions.list[0].id, factions.list[1].id);
        assert_eq!(factions.stance(a, b), Stance::Hostile);
    }

    /// UT-235 A faction's reputation is what its members think of the player on
    /// average.
    #[test]
    fn a_reputation_is_the_members_mean() {
        let (mut agents, _) = people();
        agents[0].social.player.hostility = 60.0;
        let faction = Faction {
            id: 0,
            name: "Faction 1".into(),
            members: vec![0, 1],
            age_h: 0.0,
            way: None,
            review_h: 0.0,
        };
        let rep = reputation(&faction, &agents);
        assert!((rep.hostility - 30.0).abs() < 1e-4);
    }
}
