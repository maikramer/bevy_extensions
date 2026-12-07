//! MOD-057 The simulation inside the editor, shared by every area: a `SimWorld` built
//! from the project, run at the chosen speed while it is running, and the time
//! controls of the top bar that pause, step and speed it.
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::agent::{Agent, id_at};
use noetic::noetic_core::rng::Rng;
use noetic::noetic_core::sim::tick;
use noetic::noetic_core::world::{Clock, Env, SimWorld, set_day_length};

use crate::project::{Project, StartWorld};

// ==== Config =================================================================

/// Real seconds one tick of the editor's simulation lasts: the prototype's step.
pub(crate) const TICK_S: f32 = 0.1;
/// The speeds the top bar offers (SCR-01-05).
pub(crate) const SPEEDS: [f32; 4] = [0.5, 1.0, 4.0, 16.0];
/// The most ticks one fixed step runs, so a slow frame never snowballs.
const MAX_TICKS_PER_STEP: u32 = 64;
/// The hour the test world starts at, and how many real minutes its day lasts, one of
/// the lengths on offer (API-SIM-005).
const START_HOUR: f32 = 8.0;
const START_DAY_MIN: u32 = 20;
/// How many animals of each species a new project starts with, how far from the
/// middle of the world they are born, in metres, and the seed of their numbers.
const ANIMALS_PER_SPECIES: u32 = 4;
const SPAWN_SPREAD_M: f32 = 15.0;
const WORLD_SEED: u64 = 42;
/// The seed of the numbers the animals added later are born from.
const SPAWN_SEED: u64 = 7;

// ==== Plugin =================================================================

/// Builds the simulation from the project and runs it every fixed step (SYS-06).
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Startup, start_sim)
        .add_systems(FixedUpdate, run_sim)
        .add_observer(control_sim_on_click);
}

// ==== Components =============================================================

/// A time control of the top bar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum TimeControl {
    /// SCR-01-03 Pauses or runs the simulation.
    #[default]
    PlayPause,
    /// SCR-01-04 Runs one tick, paused.
    Step,
    /// SCR-01-05 Sets the speed.
    Speed(f32),
}

// ==== Resources ==============================================================

/// RES-06 The simulation of the editor: its world, whether it runs, how fast, the part
/// of a tick the fixed steps have built up, and the numbers new animals are born from.
#[derive(Resource, Debug, Clone, PartialEq)]
pub(crate) struct SimHost {
    pub world: SimWorld,
    pub running: bool,
    pub speed: f32,
    pub accumulator: f32,
    /// Draws the seed of every animal added to the world.
    pub rng: Rng,
}

// ==== Systems ================================================================

/// Builds the simulation: the test world of the project file, or for a new project
/// its species and places with a few animals of each species near the middle.
fn start_sim(mut commands: Commands, project: Res<Project>, mut start: ResMut<StartWorld>) {
    let world = start.0.take().unwrap_or_else(|| world_from(&project));
    commands.insert_resource(SimHost {
        world,
        running: true,
        speed: 1.0,
        accumulator: 0.0,
        rng: Rng::seed(SPAWN_SEED),
    });
}

/// API-SIM-007 Runs the ticks this fixed step has built up while the simulation runs.
fn run_sim(time: Res<Time<Fixed>>, mut host: ResMut<SimHost>) {
    if !host.running {
        return;
    }
    let speed = host.speed;
    let ticks = ticks_due(&mut host.accumulator, speed, time.timestep().as_secs_f32());
    for _ in 0..ticks {
        tick(&mut host.world, TICK_S);
    }
}

/// API-SIM-001…003 A time control was clicked: the simulation pauses or runs, steps
/// once, or changes speed.
fn control_sim_on_click(
    activate: On<Activate>,
    controls: Query<&TimeControl>,
    mut host: ResMut<SimHost>,
) {
    match controls.get(activate.entity) {
        Ok(TimeControl::PlayPause) => toggle_running(&mut host),
        Ok(TimeControl::Step) => step_once(&mut host),
        Ok(TimeControl::Speed(speed)) => set_speed(&mut host, *speed),
        Err(_) => {}
    }
}

// ==== Helpers ================================================================

/// API-SIM-001 Pauses a running simulation, runs a paused one.
pub(crate) fn toggle_running(host: &mut SimHost) {
    host.running = !host.running;
}

/// API-SIM-002 Pauses the simulation and runs exactly one tick.
pub(crate) fn step_once(host: &mut SimHost) {
    host.running = false;
    tick(&mut host.world, TICK_S);
}

/// API-SIM-003 Sets the speed, if it is one the top bar offers.
pub(crate) fn set_speed(host: &mut SimHost, speed: f32) {
    if SPEEDS.contains(&speed) {
        host.speed = speed;
    }
}

/// How many ticks a fixed step of `fixed_dt` seconds runs at `speed`: the step adds
/// its share of a tick to `accumulator`, and each whole tick in it runs, at most
/// `MAX_TICKS_PER_STEP`.
fn ticks_due(accumulator: &mut f32, speed: f32, fixed_dt: f32) -> u32 {
    *accumulator += speed * fixed_dt / TICK_S;
    // at most MAX_TICKS_PER_STEP, so the cast back to u32 is exact
    let ticks = accumulator.floor().min(MAX_TICKS_PER_STEP as f32);
    *accumulator -= ticks;
    ticks as u32
}

/// The simulation of `project`: its species and places, the clock at the start hour,
/// and `ANIMALS_PER_SPECIES` animals of each species around the middle.
pub(crate) fn world_from(project: &Project) -> SimWorld {
    let mut rng = Rng::seed(WORLD_SEED);
    let mut agents = Vec::new();
    for (name, species) in &project.species {
        for _ in 0..ANIMALS_PER_SPECIES {
            let pos = Vec2::new(
                rng.range(-SPAWN_SPREAD_M, SPAWN_SPREAD_M),
                rng.range(-SPAWN_SPREAD_M, SPAWN_SPREAD_M),
            );
            let seed = u64::from(rng.below(u32::MAX));
            agents.push(Agent::spawn(id_at(agents.len()), name, species, seed, pos));
        }
    }
    let mut clock = Clock {
        hour: START_HOUR,
        secs_per_game_hour: 0.0,
    };
    set_day_length(&mut clock, START_DAY_MIN);
    SimWorld {
        env: Env {
            features: project.world_layout.clone(),
            ..Env::new(clock)
        },
        agents,
        species: project.species.clone(),
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// Bevy's default fixed step.
    const FIXED_DT: f32 = 1.0 / 64.0;

    /// A running simulation of the new project.
    fn host() -> SimHost {
        SimHost {
            world: world_from(&Project::new()),
            running: true,
            speed: 1.0,
            accumulator: 0.0,
            rng: Rng::seed(SPAWN_SEED),
        }
    }

    // ---- ticks_due ----------------------------------------------------------

    /// UT-105 At ½× the ticks come at half the rate of 1×, at 16× sixteen times as
    /// many, and one step never runs more than its cap.
    #[test]
    fn the_speed_sets_the_ticks_and_a_step_is_capped() {
        let ticks_in = |speed: f32, steps: u32| {
            let mut accumulator = 0.0;
            (0..steps)
                .map(|_| ticks_due(&mut accumulator, speed, FIXED_DT))
                .sum::<u32>()
        };
        // one real second at 1× is 1 / TICK_S ticks, give or take the last one
        let per_s = ticks_in(1.0, 64);
        assert!(per_s.abs_diff((1.0 / TICK_S) as u32) <= 1, "{per_s}");
        assert!(ticks_in(0.5, 128).abs_diff(per_s) <= 1);
        assert!(ticks_in(16.0, 64).abs_diff(16 * per_s) <= 1);
        let mut accumulator = 0.0;
        assert_eq!(
            ticks_due(&mut accumulator, 1e6, FIXED_DT),
            MAX_TICKS_PER_STEP
        );
    }

    // ---- set_speed ----------------------------------------------------------

    /// UT-106 A speed the top bar does not offer is ignored.
    #[test]
    fn an_unknown_speed_is_ignored() {
        let mut host = host();
        set_speed(&mut host, 4.0);
        set_speed(&mut host, 3.0);
        assert!((host.speed - 4.0).abs() <= f32::EPSILON);
    }

    // ---- step_once ----------------------------------------------------------

    /// UT-107 A step pauses the simulation and runs exactly one tick.
    #[test]
    fn a_step_pauses_and_runs_one_tick() {
        let mut host = host();
        let mut expected = host.world.clone();
        tick(&mut expected, TICK_S);
        step_once(&mut host);
        assert!(!host.running);
        assert_eq!(host.world, expected);
    }
}
