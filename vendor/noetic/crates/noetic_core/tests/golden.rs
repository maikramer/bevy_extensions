//! The golden determinism tests: the default world and the ecosystem of the built-in
//! species, each run from one seed, always end in the same state (NFR-01).
use std::collections::BTreeMap;

use glam::Vec2;
use noetic_core::agent::needs::Needs;
use noetic_core::agent::{Agent, AgentState, TraitMap, id_at, spawn_agent};
use noetic_core::io::read_species;
use noetic_core::model::{
    Activity, Brain, ChooseSpec, Curve, FleeTarget, GoToTarget, Locomotion, LocomotionKind, Need,
    NeedRates, Reaction, ReactionNode, Routine, Senses, Shelter, Species, Step, StepKind,
    ThreatBranch, Trait,
};
use noetic_core::sim::tick;
use noetic_core::world::{
    Clock, Env, Feature, FeatureKind, Motion, SimWorld, Stimulus, StimulusKind,
};

// ==== Config =================================================================

const SEED: u64 = 42;
const TICKS: u32 = 1000;
const STEP_SECS: f32 = 0.5;
const SECS_PER_GAME_HOUR: f32 = 30.0;
/// Dawn, so the run crosses the active hours, dusk and the night.
const START_H: f32 = 6.0;
const AGENT_COUNT: u64 = 4;
/// The one pond of the default world, a few hops from where the rabbits start.
const POND: Vec2 = Vec2::new(12.0, 5.0);
const POND_RADIUS_M: f32 = 3.0;
/// A player walking near the pond, so the rabbits that come to drink take fright.
const PLAYER: Vec2 = Vec2::new(30.0, 5.0);
/// The hash of the default world after `TICKS` steps. A change to the simulation, a
/// `rand` upgrade that changes the draws of a seed (Detailed Design 0.12), or a
/// `rand_pcg`, `enum-map` or Rust upgrade that changes how `Debug` prints the world
/// refreshes it on purpose. A new field of the world refreshes it too: the `seed` of
/// each animal (M4) only added to the text, and the world without it still hashed
/// to the value before. Hearing and smell (M4) changed it for real: the rabbits now
/// also hear the player walking by the pond. Memory (M4) changed it again: the
/// rabbits remember where they took fright and fear more near it. The id of each
/// animal and the view's copy of the herd (M5) only added to the text: the rabbits
/// live alone, so nothing reads them. So did health and the fight cooldown (M7):
/// nothing hurts the rabbits, they have no aggression to fight with, and the world
/// hashed without the two still gives the value before. The view's scent marks (M8)
/// only added to the text too: the golden rabbit does not mark. So did each animal's
/// name and lock (M8), which only the editor sets. So did the memory of a running
/// player: nobody runs here. So did each animal's rival: nobody fights here either.
/// So did the species' sensors and the conditions of its choice (M9): no game
/// registers any here. So did each animal's age and the species' life stages (M10):
/// no species here has stages, so age changes nothing. Learning (M10) changed it for
/// real: the rabbits lean toward the reactions that got them away from the player.
/// Abilities, training and instincts (M10) only added to the text: no species here
/// locks any, and no animal here has parents. Teaching (M10) changed it for real: the
/// rabbits start side by side and pass on part of what they learn to prefer. The
/// human needs, the resolve trait and the social layer (M11) only added to the text:
/// a rabbit is not social, and its resolve is drawn after everything else. So did
/// the factions and their ways of life (M12): a rabbit belongs to none. So did the
/// teach step and the steps that need an ability: no rabbit has either.
const GOLDEN: u64 = 0x9056_6c2b_e812_01ed;

// ---- the ecosystem ----------------------------------------------------------

/// The built-in species files, read as a game reads them.
const BUILT_IN: [&str; 4] = [
    include_str!("../../../assets/rabbit.noetic.ron"),
    include_str!("../../../assets/deer.noetic.ron"),
    include_str!("../../../assets/bird.noetic.ron"),
    include_str!("../../../assets/boar.noetic.ron"),
];
/// How many of each species live in the ecosystem, enough for a herd, a flock, a band
/// and a rival to fight.
const PER_SPECIES: usize = 4;
/// Where each species starts, in the order of `BUILT_IN`, all within sight of the
/// player so every one of them takes fright.
const HOMES: [Vec2; 4] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(18.0, 12.0),
    Vec2::new(-10.0, 15.0),
    Vec2::new(24.0, -2.0),
];
/// How far apart the animals of one species start.
const SPACING_M: f32 = 2.0;
/// The steps of the ecosystem run: ten game hours, from dawn into the night.
const ECOSYSTEM_TICKS: u32 = 600;
/// The hash of the ecosystem after `ECOSYSTEM_TICKS` steps. Refreshed on purpose by the
/// same changes as `GOLDEN`, and by any change to the built-in species files. Their
/// life stages (M10) only added to the text: the animals start as adults, whose stage
/// changes nothing, and only their ages read differently.
const ECOSYSTEM_GOLDEN: u64 = 0xec52_3ef1_dde1_9538;

// ---- the village -----------------------------------------------------------

/// How many humans live in the village, side by side.
const VILLAGERS: usize = 4;
/// The steps of the village run: a hundred game hours, long enough for friendships
/// to grow into factions (M12).
const VILLAGE_TICKS: u32 = 6_000;
/// The hash of the village after `VILLAGE_TICKS` steps.
const VILLAGE_GOLDEN: u64 = 0x2ec1_5881_c4a8_184c;

// ---- FNV-1a 64 --------------------------------------------------------------

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

// ==== Helpers ================================================================

/// The default world: four rabbits that graze, walk to the pond to drink, take fright at a player near it and rest, each from its own
/// seed and with its own needs, so they drift apart.
fn default_world() -> SimWorld {
    let agents = (0..AGENT_COUNT)
        .map(|id| {
            let mut needs = Needs::default();
            needs[Need::Hunger] = 20.0 * id as f32;
            needs[Need::Thirst] = 60.0 - 15.0 * id as f32;
            let mut traits = TraitMap::default();
            traits[Trait::Appetite] = 50;
            traits[Trait::Energy] = 50;
            let mut agent = Agent::new("rabbit", SEED + id, Vec2::ZERO);
            agent.id = id_at(id as usize);
            agent.needs = needs;
            agent.traits = traits;
            agent
        })
        .collect();
    SimWorld {
        env: Env {
            features: vec![Feature {
                kind: FeatureKind::Water,
                pos: POND,
                radius: POND_RADIUS_M,
            }],
            stimuli: vec![Stimulus {
                kind: StimulusKind::Player,
                pos: PLAYER,
                motion: Motion::Walk,
                in_cover: false,
            }],
            ..Env::new(Clock {
                hour: START_H,
                secs_per_game_hour: SECS_PER_GAME_HOUR,
            })
        },
        agents,
        species: BTreeMap::from([("rabbit".to_string(), rabbit())]),
    }
}

/// A diurnal rabbit that grazes when hungry, drinks when thirsty and rests when tired.
fn rabbit() -> Species {
    let activities = BTreeMap::from([
        (
            "graze".to_string(),
            activity(
                Need::Hunger,
                Curve::Linear,
                &[(StepKind::Wander, (2.0, 4.0)), (StepKind::Eat, (3.0, 6.0))],
            ),
        ),
        (
            "drink".to_string(),
            activity(
                Need::Thirst,
                Curve::Accelerating,
                &[
                    (StepKind::GoTo(GoToTarget::Water), (3.0, 8.0)),
                    (StepKind::Drink, (2.0, 4.0)),
                ],
            ),
        ),
        (
            "rest".to_string(),
            activity(
                Need::Fatigue,
                Curve::FastStart,
                &[(StepKind::Rest, (5.0, 10.0))],
            ),
        ),
    ]);
    Species {
        locomotion: Locomotion {
            kind: LocomotionKind::Ground,
            hop: true,
            speed: 2.4,
            flee_speed: 9.0,
        },
        shelter: Shelter::Burrow,
        senses: Senses {
            vision: 30.0,
            angle: 340.0,
            hearing: 45.0,
            smell: 20.0,
            night_vision: 0.55,
        },
        needs: NeedRates {
            hunger_per_h: 12.0,
            thirst_per_h: 15.0,
            fatigue_per_h: 8.0,
            fear_threshold: 50.0,
        },
        routine: Routine::Diurnal,
        brain: Brain {
            threat: ThreatBranch {
                first: vec![("freeze".to_string(), 60), ("flee".to_string(), 40)],
                reactions: BTreeMap::from([
                    (
                        "freeze".to_string(),
                        ReactionNode {
                            do_: Reaction::Freeze { secs: 2.0 },
                            next: vec![("flee".to_string(), 100)],
                        },
                    ),
                    (
                        "flee".to_string(),
                        ReactionNode {
                            do_: Reaction::Flee {
                                to: FleeTarget::Away,
                            },
                            next: Vec::new(),
                        },
                    ),
                ]),
            },
            choose: ChooseSpec {
                noise: 0.2,
                options: activities.keys().cloned().collect(),
                ..ChooseSpec::default()
            },
        },
        activities,
        ..Species::default()
    }
}

/// An activity of weight 1 that lowers `need`, done as `steps` in order.
fn activity(need: Need, curve: Curve, steps: &[(StepKind, (f32, f32))]) -> Activity {
    Activity {
        need,
        curve,
        weight: 1.0,
        steps: steps
            .iter()
            .map(|&(do_, secs)| Step {
                do_,
                secs,
                anim: None,
                ability: None,
            })
            .collect(),
    }
}

/// The ecosystem: four of each built-in species around a pond, a meadow, a burrow,
/// bushes, trees, mud and cover, with a player walking among them.
fn ecosystem() -> SimWorld {
    let models: Vec<Species> = BUILT_IN
        .iter()
        .map(|text| read_species(text).expect("a built-in species reads").0)
        .collect();
    let place = |kind, x, y, radius| Feature {
        kind,
        pos: Vec2::new(x, y),
        radius,
    };
    let mut world = SimWorld {
        env: Env {
            features: vec![
                place(FeatureKind::Water, POND.x, POND.y, POND_RADIUS_M),
                place(FeatureKind::Food, 0.0, 10.0, 6.0),
                place(FeatureKind::Burrow, -5.0, -5.0, 1.0),
                place(FeatureKind::Bush, 5.0, -8.0, 2.0),
                place(FeatureKind::Tree, -12.0, 18.0, 3.0),
                place(FeatureKind::Mud, 14.0, -18.0, 3.0),
                place(FeatureKind::Cover, 20.0, 20.0, 4.0),
            ],
            stimuli: vec![Stimulus {
                kind: StimulusKind::Player,
                pos: PLAYER,
                motion: Motion::Walk,
                in_cover: false,
            }],
            ..Env::new(Clock {
                hour: START_H,
                secs_per_game_hour: SECS_PER_GAME_HOUR,
            })
        },
        agents: Vec::new(),
        species: models
            .iter()
            .map(|model| (model.species.clone(), model.clone()))
            .collect(),
    };
    let mut seed = SEED;
    for (model, home) in models.iter().zip(HOMES) {
        for n in 0..PER_SPECIES {
            let pos = home + Vec2::new(n as f32 * SPACING_M, 0.0);
            spawn_agent(&mut world, &model.species, pos, seed);
            seed += 1;
        }
    }
    world
}

/// The village: four strangers of the built-in human around a meadow, a pond, a tree
/// and a home, with no player.
fn village() -> SimWorld {
    let (human, _) = read_species(include_str!("../../../assets/human.noetic.ron"))
        .expect("the built-in human reads");
    let place = |kind, x, y, radius| Feature {
        kind,
        pos: Vec2::new(x, y),
        radius,
    };
    let mut world = SimWorld {
        env: Env {
            features: vec![
                place(FeatureKind::Water, POND.x, POND.y, POND_RADIUS_M),
                place(FeatureKind::Food, 0.0, 10.0, 6.0),
                place(FeatureKind::Tree, -12.0, 18.0, 3.0),
                place(FeatureKind::Home, -5.0, -5.0, 2.0),
            ],
            ..Env::new(Clock {
                hour: START_H,
                secs_per_game_hour: SECS_PER_GAME_HOUR,
            })
        },
        agents: Vec::new(),
        species: BTreeMap::from([(human.species.clone(), human)]),
    };
    for n in 0..VILLAGERS {
        let pos = Vec2::new(n as f32 * SPACING_M, 0.0);
        spawn_agent(&mut world, "human", pos, SEED + n as u64);
    }
    world
}

/// FNV-1a over the bytes: written here rather than `DefaultHasher`, whose algorithm
/// may change between Rust releases and would break the golden value with it.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

// ==== Tests ==================================================================

/// UT-025 The default world run from `SEED` for `TICKS` ticks always ends in the
/// golden state, bit for bit on the same platform.
#[test]
fn the_default_world_always_ends_in_the_golden_state() {
    let mut world = default_world();
    let mut reacted = false;
    for _ in 0..TICKS {
        tick(&mut world, STEP_SECS);
        reacted |= world
            .agents
            .iter()
            .any(|agent| matches!(agent.state, AgentState::Reacting { .. }));
    }
    // a run where nobody takes fright would leave the reaction graph out of the hash
    assert!(reacted, "no rabbit reacted to the player");
    // `Debug` prints every f32 with the digits that read back to the same bits, so
    // the text holds the whole state exactly
    let hash = fnv1a(format!("{world:?}").as_bytes());
    assert_eq!(
        hash, GOLDEN,
        "state hash {hash:#018x} is not the golden one"
    );
}

/// UT-202 The ecosystem of the four built-in species run from `SEED` always ends in its
/// golden state, and every species took fright on the way, so herds, flocks, bands and
/// their alarms are part of the hash.
#[test]
fn the_ecosystem_always_ends_in_its_golden_state() {
    let mut world = ecosystem();
    let mut frightened = BTreeMap::new();
    for _ in 0..ECOSYSTEM_TICKS {
        tick(&mut world, STEP_SECS);
        for agent in &world.agents {
            if matches!(agent.state, AgentState::Reacting { .. }) {
                frightened.insert(agent.species.clone(), true);
            }
        }
    }
    assert_eq!(
        frightened.len(),
        world.species.len(),
        "only {:?} took fright",
        frightened.keys().collect::<Vec<_>>()
    );
    let hash = fnv1a(format!("{world:?}").as_bytes());
    assert_eq!(
        hash, ECOSYSTEM_GOLDEN,
        "state hash {hash:#018x} is not the golden one"
    );
}

/// UT-230 The village of four strangers run from `SEED` always ends in its golden
/// state, and its humans got to know one another on the way (FR-909) and formed a
/// faction (FR-904).
#[test]
fn the_village_always_ends_in_its_golden_state() {
    let mut world = village();
    for _ in 0..VILLAGE_TICKS {
        tick(&mut world, STEP_SECS);
    }
    let known: usize = world.agents.iter().map(|a| a.social.known.len()).sum();
    assert!(known > 0, "nobody met anybody");
    assert!(!world.env.factions.list.is_empty(), "no faction formed");
    let hash = fnv1a(format!("{world:?}").as_bytes());
    assert_eq!(
        hash, VILLAGE_GOLDEN,
        "state hash {hash:#018x} is not the golden one"
    );
}
