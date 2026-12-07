//! Ways of life in a running world (FR-911): a starving band that has killed before
//! settles into cannibalism and turns on the others, with nothing set by hand but
//! where it began.
use std::collections::BTreeMap;

use glam::Vec2;
use noetic_core::agent::{AgentState, spawn_agent};
use noetic_core::factions::Stance;
use noetic_core::io::read_species;
use noetic_core::model::Need;
use noetic_core::relations::{Act, Relation};
use noetic_core::sim::tick;
use noetic_core::world::{Clock, Env, Feature, FeatureKind, SimWorld};

// ==== Config =================================================================

const SEED: u64 = 7;
const STEP_SECS: f32 = 0.5;
const SECS_PER_GAME_HOUR: f32 = 30.0;
/// How long a faction lasts before it takes up a way of life, cut short for the test.
const SETTLE_H: f32 = 2.0;
/// The steps the world runs: six game hours, past the settling and into the raids.
const TICKS: u32 = 360;
/// The two bands, three humans each, side by side.
const BAND_A: [usize; 3] = [0, 1, 2];
const BAND_B: [usize; 3] = [3, 4, 5];
const BAND_GAP_M: f32 = 6.0;

// ==== Helpers ================================================================

/// Six humans in two bands that each trust their own: band A starving and with two
/// kills each behind it, band B fed and peaceful.
fn two_bands() -> SimWorld {
    let (mut human, _) =
        read_species(include_str!("../../../assets/human.noetic.ron")).expect("the human reads");
    if let Some(social) = human.social.as_mut() {
        social.settle_h = SETTLE_H;
    }
    let mut world = SimWorld {
        env: Env {
            features: vec![Feature {
                kind: FeatureKind::Home,
                pos: Vec2::new(5.0, 3.0),
                radius: 2.0,
            }],
            ..Env::new(Clock {
                hour: 8.0,
                secs_per_game_hour: SECS_PER_GAME_HOUR,
            })
        },
        agents: Vec::new(),
        species: BTreeMap::from([(human.species.clone(), human)]),
    };
    for n in 0..6 {
        let x = if n < 3 {
            n as f32
        } else {
            BAND_GAP_M + n as f32
        };
        spawn_agent(&mut world, "human", Vec2::new(x, 0.0), SEED + n as u64);
    }
    for band in [BAND_A, BAND_B] {
        for &a in &band {
            for &b in &band {
                if a != b {
                    let trust = Relation {
                        trust: 80.0,
                        hostility: 0.0,
                    };
                    world.agents[a].social.known.insert(b as u32, trust);
                }
            }
        }
    }
    for &a in &BAND_A {
        let agent = &mut world.agents[a];
        agent.needs[Need::Hunger] = 95.0;
        agent.needs[Need::Resources] = 95.0;
        agent.social.acts.insert(Act::Killed, 2);
    }
    world
}

// ==== Tests ==================================================================

/// UT-242 The starving band that killed before becomes cannibals once settled, while
/// the other does not, the two become hostile, and the cannibals hurt the others.
#[test]
fn a_starving_band_turns_cannibal_and_raids() {
    let mut world = two_bands();
    let full = world.species.get("human").map_or(0.0, |s| s.health.max);
    let (mut turned, mut hostile, mut raided) = (false, false, false);
    for _ in 0..TICKS {
        tick(&mut world, STEP_SECS);
        let factions = &world.env.factions;
        if let (Some(a), Some(b)) = (factions.of(0), factions.of(3)) {
            turned |=
                a.way.as_deref() == Some("cannibals") && b.way.as_deref() != Some("cannibals");
            hostile |= factions.stance(a.id, b.id) == Stance::Hostile;
        }
        raided |= BAND_B.iter().any(|&b| {
            let agent = &world.agents[b];
            agent.state == AgentState::Dead || agent.health < full
        });
    }
    assert!(
        turned,
        "band A never turned cannibal: {:?}",
        world.env.factions
    );
    assert!(hostile, "the bands were never hostile");
    assert!(raided, "nobody of band B was hurt");
}
