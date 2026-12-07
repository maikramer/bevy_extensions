//! The reaction test (MOD-014, FR-406): the same stimulus put in front of each animal
//! of a world on its own, running the real brain on an isolated copy, to see how
//! differently each reacts. The world it copies is never changed.

use crate::agent::{Agent, AgentState};
use crate::rng::Rng;
use crate::sim::tick;
use crate::world::{Env, Motion, SimWorld, Stimulus, StimulusKind, Wind};

// ==== Config =================================================================

/// How long one step of the test lasts, in seconds: the game's fixed step (PF-08).
const STEP_S: f32 = 1.0 / 64.0;
/// How far around the animal the copy keeps the world's places, in metres (ALG-12).
const PLACES_WITHIN_M: f32 = 80.0;
/// What the copy's seed is mixed with, so the test draws apart from the live animal
/// yet the same on every run (API-COR-017).
const SANDBOX_SEED: u64 = 0x5EED;
/// The longest a test runs, in seconds, so a bad length never hangs the editor.
const MAX_TEST_S: f32 = 60.0;

// ==== Sandbox ================================================================

/// FR-406 Where the wind blows in the test: calm, carrying the stimulus' scent to the
/// animal, or blowing it away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TestWind {
    #[default]
    Calm,
    Carries,
    Against,
}

/// FR-406 The situation of a reaction test: what the stimulus is and how it moves,
/// how many metres from the animal, whether in front of it or behind, and the wind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TestSituation {
    pub kind: StimulusKind,
    pub motion: Motion,
    pub dist_m: f32,
    pub behind: bool,
    pub wind: TestWind,
}

/// What an animal was doing for a while of the test: choosing, an activity, a
/// reaction to danger, or dead.
#[derive(Debug, Clone, PartialEq)]
pub enum Doing {
    Choosing,
    Activity(String),
    Reaction(String),
    Dead,
}

/// One stretch of the test during which the animal kept doing the same thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub doing: Doing,
    pub secs: f32,
}

/// API-IND-008 How one animal went through the test: its id, what it did in order,
/// and whether it reacted at all.
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxResult {
    pub id: u32,
    pub segments: Vec<Segment>,
    pub reacted: bool,
}

// ==== Systems ================================================================

/// API-IND-008 Runs the reaction test for `secs` seconds on each animal of `peers`
/// (ALG-12): each alone in a copy of `src` with the same species and the places within
/// `PLACES_WITHIN_M`, calm and choosing, drawing from its own fixed seed, with the
/// stimulus of `situation` around it; the copy ticks in fixed steps for `secs`, kept
/// within 0–`MAX_TEST_S`, and what the animal does is recorded. An id `src` does not
/// hold, and a dead animal, are skipped.
pub fn run_sandbox(
    src: &SimWorld,
    peers: &[u32],
    situation: &TestSituation,
    secs: f32,
) -> Vec<SandboxResult> {
    peers
        .iter()
        .filter_map(|&id| src.agents.iter().find(|a| a.id == id))
        .filter(|agent| agent.state != AgentState::Dead)
        .flat_map(|agent| run_group(src, &[agent], situation, secs))
        .collect()
}

/// API-IND-008 Runs the reaction test on the living members of `faction` together
/// (FR-908): one copy of `src` holds them all, the stimulus around the first, so they
/// warn, defend and flee with one another as they would; one result per member.
pub fn run_sandbox_together(
    src: &SimWorld,
    members: &[u32],
    situation: &TestSituation,
    secs: f32,
) -> Vec<SandboxResult> {
    let group: Vec<&Agent> = members
        .iter()
        .filter_map(|&id| src.agents.iter().find(|a| a.id == id))
        .filter(|agent| agent.state != AgentState::Dead)
        .collect();
    run_group(src, &group, situation, secs)
}

// ==== Helpers ================================================================

/// The test of `group` together in a copy of `src`, the stimulus placed around the
/// first and the places taken within `PLACES_WITHIN_M` of it, with the factions of
/// `src` so its members still know one another; one result per animal of `group`.
fn run_group(
    src: &SimWorld,
    group: &[&Agent],
    situation: &TestSituation,
    secs: f32,
) -> Vec<SandboxResult> {
    let copies: Vec<Agent> = group
        .iter()
        .map(|agent| {
            let mut copy = (*agent).clone();
            copy.state = AgentState::Choosing;
            copy.fear = 0.0;
            copy.goal = None;
            copy.threat = None;
            copy.rival = None;
            copy.rng = Rng::seed(agent.seed ^ SANDBOX_SEED);
            copy
        })
        .collect();
    let Some(first) = copies.first() else {
        return Vec::new();
    };
    let side = if situation.behind {
        -first.heading
    } else {
        first.heading
    };
    let at = first.pos + side * situation.dist_m;
    let to_animal = (first.pos - at).normalize_or_zero();
    let wind = match situation.wind {
        TestWind::Calm => Wind::default(),
        TestWind::Carries => Wind { dir: to_animal },
        TestWind::Against => Wind { dir: -to_animal },
    };
    let places = src
        .env
        .features
        .iter()
        .filter(|f| f.pos.distance(first.pos) <= PLACES_WITHIN_M)
        .copied()
        .collect();
    let mut world = SimWorld {
        env: Env {
            features: places,
            stimuli: vec![Stimulus {
                kind: situation.kind,
                pos: at,
                motion: situation.motion,
                in_cover: false,
            }],
            wind,
            marks: src.env.marks.clone(),
            factions: src.env.factions.clone(),
            ..Env::new(src.env.clock)
        },
        agents: copies,
        species: src.species.clone(),
    };
    let mut segments: Vec<Vec<Segment>> = vec![Vec::new(); group.len()];
    let secs = if secs.is_finite() {
        secs.clamp(0.0, MAX_TEST_S)
    } else {
        0.0
    };
    // a minute at most, so the cast to a step count is exact
    let steps = (secs / STEP_S).round() as usize;
    for _ in 0..steps {
        tick(&mut world, STEP_S);
        for (agent, recorded) in world.agents.iter().zip(&mut segments) {
            let doing = doing_of(agent);
            match recorded.last_mut() {
                Some(last) if last.doing == doing => last.secs += STEP_S,
                _ => recorded.push(Segment {
                    doing,
                    secs: STEP_S,
                }),
            }
        }
    }
    group
        .iter()
        .zip(segments)
        .map(|(agent, segments)| {
            let reacted = segments
                .iter()
                .any(|s| matches!(s.doing, Doing::Reaction(_)));
            SandboxResult {
                id: agent.id,
                segments,
                reacted,
            }
        })
        .collect()
}

/// What the animal is doing now, as the test records it.
fn doing_of(agent: &Agent) -> Doing {
    match &agent.state {
        AgentState::Choosing => Doing::Choosing,
        AgentState::InActivity { act, .. } => Doing::Activity(act.clone()),
        AgentState::Reacting { node, .. } => Doing::Reaction(node.clone()),
        AgentState::Dead => Doing::Dead,
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use glam::Vec2;

    use super::*;
    use crate::model::{FleeTarget, Reaction, ReactionNode, Species, ThreatBranch, Trait};
    use crate::world::Clock;

    /// How long the test runs: long enough for a bold animal, whose fear rises at
    /// 24 a second against 12 fading, to pass the threshold of 50.
    const TEST_S: f32 = 6.0;

    /// A world at noon with a fearful and a bold animal of a species that flees
    /// straight away when afraid.
    fn two_temperaments() -> SimWorld {
        let mut species = Species::diurnal(0.0);
        species.brain.threat = ThreatBranch {
            first: vec![("flee".to_string(), 100)],
            reactions: BTreeMap::from([(
                "flee".to_string(),
                ReactionNode {
                    do_: Reaction::Flee {
                        to: FleeTarget::Away,
                    },
                    next: Vec::new(),
                },
            )]),
        };
        let mut fearful = Agent::calm();
        fearful.traits[Trait::Fear] = 100;
        let mut bold = Agent::calm();
        bold.id = 1;
        bold.pos = Vec2::Y * 50.0;
        SimWorld {
            env: Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            }),
            agents: vec![fearful, bold],
            species: BTreeMap::from([("test".to_string(), species)]),
        }
    }

    /// A player running 5 m in front of the animal, in calm air.
    fn running_player() -> TestSituation {
        TestSituation {
            kind: StimulusKind::Player,
            motion: Motion::Run,
            dist_m: 5.0,
            behind: false,
            wind: TestWind::Calm,
        }
    }

    // ---- run_sandbox --------------------------------------------------------

    /// UT-180 The same stimulus gives each animal its own reaction, every stretch of
    /// the test adds up to its length, an unknown id and a dead animal are skipped, a
    /// length that is not finite runs nothing, and the world it copied is left as it
    /// was.
    #[test]
    fn each_animal_reacts_alone_and_the_world_stays() {
        let world = two_temperaments();
        let before = world.clone();
        let results = run_sandbox(&world, &[0, 1, 7], &running_player(), TEST_S);
        assert_eq!(world, before);
        let mut dead = world.clone();
        if let Some(fearful) = dead.agents.first_mut() {
            fearful.state = AgentState::Dead;
        }
        let alive: Vec<u32> = run_sandbox(&dead, &[0, 1], &running_player(), f32::INFINITY)
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(alive, [1]);
        let ids: Vec<u32> = results.iter().map(|r| r.id).collect();
        assert_eq!(ids, [0, 1]);
        assert!(results.iter().all(|r| r.reacted));
        for result in &results {
            let total: f32 = result.segments.iter().map(|s| s.secs).sum();
            assert!((total - TEST_S).abs() <= 1e-3, "{total}");
        }
        let first_reaction = |r: &SandboxResult| {
            r.segments
                .iter()
                .take_while(|s| !matches!(s.doing, Doing::Reaction(_)))
                .map(|s| s.secs)
                .sum::<f32>()
        };
        let (fearful, bold) = match results.as_slice() {
            [fearful, bold] => (first_reaction(fearful), first_reaction(bold)),
            _ => panic!("two results"),
        };
        assert!(
            fearful < bold,
            "the fearful one reacts first: {fearful} < {bold}"
        );
    }

    /// UT-181 The same test run twice gives the same results.
    #[test]
    fn the_test_runs_the_same_twice() {
        let world = two_temperaments();
        let first = run_sandbox(&world, &[0, 1], &running_player(), 2.0);
        assert_eq!(first, run_sandbox(&world, &[0, 1], &running_player(), 2.0));
    }

    // ---- run_sandbox_together ------------------------------------------------

    /// UT-244 A faction tested together gives one result per living member, in their
    /// order, and leaves out an id the world does not hold.
    #[test]
    fn a_faction_is_tested_together() {
        use crate::agent::spawn_agent;
        use crate::model::Species;
        use crate::world::{Clock, Motion, StimulusKind};

        let mut world = SimWorld {
            env: Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            }),
            agents: Vec::new(),
            species: BTreeMap::from([("test".to_string(), Species::default())]),
        };
        for n in 0..3 {
            spawn_agent(&mut world, "test", Vec2::X * n as f32, n);
        }
        let situation = TestSituation {
            kind: StimulusKind::Player,
            motion: Motion::Walk,
            dist_m: 10.0,
            behind: false,
            wind: TestWind::Calm,
        };
        let results = run_sandbox_together(&world, &[2, 0, 99], &situation, 1.0);
        let ids: Vec<u32> = results.iter().map(|r| r.id).collect();
        assert_eq!(ids, [2, 0]);
    }
}
