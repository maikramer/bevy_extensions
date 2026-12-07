//! The simulation threads.
//!
//! Two threads at most: one for direct sound, one for reflections. Both sleep until the game
//! thread publishes a new [`Frame`] — the simulation runs at most once per game frame instead of
//! spinning — and both hand their results to the audio thread through an [`ArcSwap`].
//!
//! Everything that changes what the simulator knows — sources added and removed, meshes added to
//! and removed from the scene — is queued as a [`Command`] and applied by the direct thread right
//! before it commits, so no Steam Audio list is ever modified on one thread while another commits
//! it. A source is simulated, and so becomes audible, only once that commit has happened: an
//! uncommitted source would come back from the simulation at full level and unoccluded.
//!
//! Steam Audio cannot commit while a simulation runs (audionimbus serialises the two). With
//! reflections on, a commit therefore waits for the reflections pass in progress, which delays
//! the direct sound of that one frame.
//!
//! A source leaves the reflections pass when the game thread stops asking for it: Steam Audio
//! keeps simulating a source until it is given inputs without the reflections flag, so the
//! reflections thread sends those to every source that lost its place in the budget.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use arc_swap::ArcSwap;
use audionimbus::dynamic::{
    ReflectionEffectParams, Scene, SimulationInputs, SimulationSharedInputs, Simulator, Source,
    StaticMesh,
};
use audionimbus::{DirectEffectParams, SimulationFlags, StaticMeshHandle};
use bevy::log::{error, warn};
use bevy::prelude::Entity;

/// How many superseded results a thread keeps alive after publishing a new one.
///
/// The audio thread reads a result under an `arc_swap::Guard`. If that guard turned out to be the
/// last reference, the audio thread would free the map — a call into the allocator in the audio
/// callback. Keeping the last few results alive on the simulation thread makes that practically
/// impossible: a guard lives for one audio frame (milliseconds), a result is superseded at most
/// once per game frame.
const KEEP_ALIVE: usize = 8;

/// A change to what the simulator knows, applied on the next commit.
pub(crate) enum Command {
    /// Adds a source, replacing the entity's previous one.
    AddSource(Entity, Source),
    /// Removes the entity's source.
    RemoveSource(Entity),
    /// Replaces the entity's static mesh; `None` removes it.
    SetMesh(Entity, Option<StaticMesh>),
}

/// One source's inputs for one frame.
pub(crate) struct SourceFrame {
    pub(crate) entity: Entity,
    pub(crate) inputs: SimulationInputs,
    /// Whether reflections are simulated for the source this frame.
    pub(crate) reflections: bool,
}

/// Everything the simulation needs for one game frame.
pub(crate) struct Frame {
    pub(crate) shared: SimulationSharedInputs,
    pub(crate) sources: Vec<SourceFrame>,
}

/// Direct-sound results by source.
pub(crate) type DirectOutput = HashMap<Entity, DirectEffectParams>;

/// Reflection results by source.
pub(crate) struct ReflectionsOutput(pub(crate) HashMap<Entity, ReflectionEffectParams>);

// SAFETY: `ReflectionEffectParams` is `Send` but not `Sync` because it carries raw pointers: the
// source it retains and the impulse response Steam Audio keeps for it. The audio thread only
// reads it (`ReflectionEffect::apply` takes it by reference) and never through more than one
// thread mutating it; the simulation thread never touches a published map again. Steam Audio
// overwrites the impulse response in place on its next reflections run, which can tear one frame
// of reverb — the trade-off audionimbus' own `wiring` documents and accepts.
unsafe impl Sync for ReflectionsOutput {}

/// The audio thread's views of the latest results.
#[derive(Clone)]
pub(crate) struct Outputs {
    pub(crate) direct: Arc<ArcSwap<DirectOutput>>,
    pub(crate) reflections: Option<Arc<ArcSwap<ReflectionsOutput>>>,
}

struct State {
    frame: Option<Arc<Frame>>,
    generation: u64,
    commands: Vec<Command>,
    paused: bool,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// The sources the last commit made known, for the reflections thread.
    committed: ArcSwap<HashMap<Entity, Source>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Blocks until a frame newer than `seen` is published. `None` on shutdown.
    fn next_frame(
        &self,
        seen: &mut u64,
        take_commands: bool,
    ) -> Option<(Arc<Frame>, Vec<Command>)> {
        let mut state = self.lock();
        loop {
            if state.shutdown {
                return None;
            }
            if !state.paused
                && state.generation != *seen
                && let Some(frame) = &state.frame
            {
                let frame = frame.clone();
                *seen = state.generation;
                let commands = if take_commands {
                    std::mem::take(&mut state.commands)
                } else {
                    Vec::new()
                };
                return Some((frame, commands));
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

/// The running simulation threads.
pub(crate) struct Simulation {
    shared: Arc<Shared>,
    outputs: Outputs,
    threads: Vec<JoinHandle<()>>,
}

impl Simulation {
    /// Starts the direct thread, and the reflections thread when `reflections` is set.
    pub(crate) fn spawn(
        simulator: Simulator,
        scene: Scene,
        reflections: bool,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                frame: None,
                generation: 0,
                commands: Vec::new(),
                paused: false,
                shutdown: false,
            }),
            wake: Condvar::new(),
            committed: ArcSwap::from_pointee(HashMap::new()),
        });
        let outputs = Outputs {
            direct: Arc::new(ArcSwap::from_pointee(HashMap::new())),
            reflections: reflections
                .then(|| Arc::new(ArcSwap::from_pointee(ReflectionsOutput(HashMap::new())))),
        };

        let mut threads = Vec::new();
        {
            let (shared, simulator, output) =
                (shared.clone(), simulator.clone(), outputs.direct.clone());
            threads.push(
                std::thread::Builder::new()
                    .name("steam-audio-direct".into())
                    .spawn(move || direct_thread(&shared, &simulator, scene, &output))?,
            );
        }
        if let Some(output) = &outputs.reflections {
            let (thread_shared, output) = (shared.clone(), output.clone());
            let spawned = std::thread::Builder::new()
                .name("steam-audio-reflections".into())
                .spawn(move || reflections_thread(&thread_shared, &simulator, &output));
            match spawned {
                Ok(thread) => threads.push(thread),
                Err(error) => {
                    // Stop the direct thread again before reporting.
                    drop(Self {
                        shared,
                        outputs,
                        threads,
                    });
                    return Err(error);
                }
            }
        }
        Ok(Self {
            shared,
            outputs,
            threads,
        })
    }

    pub(crate) fn outputs(&self) -> Outputs {
        self.outputs.clone()
    }

    /// Queues a change for the next commit.
    pub(crate) fn command(&self, command: Command) {
        self.shared.lock().commands.push(command);
    }

    /// Hands the threads a new frame and wakes them.
    pub(crate) fn publish(&self, frame: Frame) {
        let mut state = self.shared.lock();
        state.frame = Some(Arc::new(frame));
        state.generation = state.generation.wrapping_add(1);
        drop(state);
        self.shared.wake.notify_all();
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.shared.lock().paused = paused;
        self.shared.wake.notify_all();
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.wake.notify_all();
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                error!("a Steam Audio simulation thread panicked");
            }
        }
    }
}

/// Swaps in `value` and keeps the superseded result alive for a while (see [`KEEP_ALIVE`]).
pub(crate) fn publish_output<T>(swap: &ArcSwap<T>, retired: &mut VecDeque<Arc<T>>, value: T) {
    retired.push_back(swap.swap(Arc::new(value)));
    while retired.len() > KEEP_ALIVE {
        retired.pop_front();
    }
}

fn direct_thread(
    shared: &Shared,
    simulator: &Simulator,
    mut scene: Scene,
    output: &ArcSwap<DirectOutput>,
) {
    let mut sources: HashMap<Entity, Source> = HashMap::new();
    let mut meshes: HashMap<Entity, StaticMeshHandle> = HashMap::new();
    let mut retired = VecDeque::new();
    let mut seen = 0;

    while let Some((frame, commands)) = shared.next_frame(&mut seen, true) {
        if !commands.is_empty() {
            apply(commands, simulator, &mut scene, &mut sources, &mut meshes);
            shared.committed.store(Arc::new(sources.clone()));
        }

        if let Err(error) = simulator.set_shared_inputs(SimulationFlags::DIRECT, &frame.shared) {
            error!("Steam Audio direct shared inputs: {error}");
            continue;
        }
        for source_frame in &frame.sources {
            if let Some(source) = sources.get(&source_frame.entity)
                && let Err(error) =
                    source.set_inputs_subset(SimulationFlags::DIRECT, &source_frame.inputs)
            {
                error!(
                    "Steam Audio direct inputs of {}: {error}",
                    source_frame.entity
                );
            }
        }
        if let Err(error) = simulator.run_direct() {
            error!("Steam Audio direct simulation: {error}");
            continue;
        }
        let mut results = HashMap::with_capacity(frame.sources.len());
        for source_frame in &frame.sources {
            if let Some(source) = sources.get(&source_frame.entity) {
                match source.get_direct_outputs() {
                    Ok(params) => {
                        results.insert(source_frame.entity, params);
                    }
                    Err(error) => {
                        error!(
                            "Steam Audio direct outputs of {}: {error}",
                            source_frame.entity
                        );
                    }
                }
            }
        }
        publish_output(output, &mut retired, results);
    }
}

/// Applies queued changes and commits them.
fn apply(
    commands: Vec<Command>,
    simulator: &Simulator,
    scene: &mut Scene,
    sources: &mut HashMap<Entity, Source>,
    meshes: &mut HashMap<Entity, StaticMeshHandle>,
) {
    let mut scene_changed = false;
    for command in commands {
        match command {
            Command::AddSource(entity, source) => {
                if let Some(old) = sources.remove(&entity) {
                    remove_source(simulator, entity, &old);
                }
                match simulator.try_add_source(&source) {
                    Ok(()) => {
                        sources.insert(entity, source);
                    }
                    Err(error) => error!("adding the Steam Audio source of {entity}: {error}"),
                }
            }
            Command::RemoveSource(entity) => {
                if let Some(old) = sources.remove(&entity) {
                    remove_source(simulator, entity, &old);
                }
            }
            Command::SetMesh(entity, mesh) => {
                if let Some(handle) = meshes.remove(&entity) {
                    scene.remove_static_mesh(handle);
                    scene_changed = true;
                }
                if let Some(mesh) = mesh {
                    match scene.try_add_static_mesh(mesh) {
                        Ok(handle) => {
                            meshes.insert(entity, handle);
                        }
                        Err(error) => error!("adding the acoustic mesh of {entity}: {error}"),
                    }
                    scene_changed = true;
                }
            }
        }
    }
    // A committed scene only reaches the simulator with the simulator commit after it.
    if scene_changed {
        scene.commit();
    }
    simulator.commit();
}

fn remove_source(simulator: &Simulator, entity: Entity, source: &Source) {
    if let Err(error) = simulator.try_remove_source(source) {
        warn!("removing the Steam Audio source of {entity}: {error}");
    }
}

/// The inputs that take a source out of the reflections pass: Steam Audio's `enabled` is the
/// reflections bit of the last inputs it was given, so these carry none.
fn without_reflections(inputs: &SimulationInputs) -> SimulationInputs {
    let mut inputs = inputs.clone();
    inputs.parameters.reflections = None;
    inputs
}

fn reflections_thread(shared: &Shared, simulator: &Simulator, output: &ArcSwap<ReflectionsOutput>) {
    let mut retired = VecDeque::new();
    let mut seen = 0;
    let mut published_empty = true;
    // The sources this thread switched reflections on for and has not switched off again.
    let mut enabled: HashSet<Entity> = HashSet::new();

    while let Some((frame, _)) = shared.next_frame(&mut seen, false) {
        let sources = shared.committed.load_full();
        let wanted: Vec<(&SourceFrame, &Source)> = frame
            .sources
            .iter()
            .filter(|source_frame| source_frame.reflections)
            .filter_map(|source_frame| {
                sources
                    .get(&source_frame.entity)
                    .filter(|source| source.flags().contains(SimulationFlags::REFLECTIONS))
                    .map(|source| (source_frame, source))
            })
            .collect();

        // Steam Audio keeps a source in the reflections pass until it is given inputs without the
        // reflections flag: nothing else clears its `enabled`. A source `publish` no longer asks
        // for (a nearer one took its place in `max_sources`) would otherwise stay in the pass —
        // counted against the maximum, which logs a warning on every pass and then drops the
        // newest sources, and ray-traced for a reverb its processor no longer plays.
        enabled.retain(|entity| sources.contains_key(entity));
        let left: Vec<Entity> = enabled
            .iter()
            .copied()
            .filter(|entity| {
                !wanted
                    .iter()
                    .any(|(source_frame, _)| source_frame.entity == *entity)
            })
            .collect();
        for entity in left {
            enabled.remove(&entity);
            let Some(source) = sources
                .get(&entity)
                .filter(|source| source.flags().contains(SimulationFlags::REFLECTIONS))
            else {
                continue;
            };
            // A source the game has dropped is no longer in the frame. It leaves the simulator
            // with the direct thread's next commit, which this pass need not wait for: switch it
            // off all the same, or it is counted — and ray-traced — once more.
            let inputs = frame
                .sources
                .iter()
                .find(|source_frame| source_frame.entity == entity)
                .map_or_else(SimulationInputs::default, |source_frame| {
                    without_reflections(&source_frame.inputs)
                });
            if let Err(error) = source.set_inputs_subset(SimulationFlags::REFLECTIONS, &inputs) {
                error!("Steam Audio reflections off for {entity}: {error}");
            }
        }

        if wanted.is_empty() {
            if !published_empty {
                publish_output(output, &mut retired, ReflectionsOutput(HashMap::new()));
                published_empty = true;
            }
            continue;
        }

        if let Err(error) = simulator.set_shared_inputs(SimulationFlags::REFLECTIONS, &frame.shared)
        {
            error!("Steam Audio reflections shared inputs: {error}");
            continue;
        }
        for (source_frame, source) in &wanted {
            match source.set_inputs_subset(SimulationFlags::REFLECTIONS, &source_frame.inputs) {
                Ok(()) => {
                    enabled.insert(source_frame.entity);
                }
                Err(error) => error!(
                    "Steam Audio reflections inputs of {}: {error}",
                    source_frame.entity
                ),
            }
        }
        if let Err(error) = simulator.run_reflections() {
            error!("Steam Audio reflections simulation: {error}");
            continue;
        }
        let mut results = HashMap::with_capacity(wanted.len());
        for (source_frame, source) in &wanted {
            match source.get_reflections_outputs() {
                Ok(params) => {
                    results.insert(source_frame.entity, params);
                }
                Err(error) => error!(
                    "Steam Audio reflections outputs of {}: {error}",
                    source_frame.entity
                ),
            }
        }
        publish_output(output, &mut retired, ReflectionsOutput(results));
        published_empty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::coordinate_system;
    use crate::source::SpatialSource;
    use audionimbus::dynamic::{
        ReflectionsSettings as SteamReflectionsSettings, SimulationParameters, SimulationSettings,
    };
    use audionimbus::{
        AudioSettings, Context, ContextSettings, ConvolutionParameters, ConvolutionSettings,
        DirectSimulationSettings, RayTracerSettings, ReflectionsSharedInputs, log_callback,
    };
    use bevy::prelude::{GlobalTransform, Transform};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Everything Steam Audio logs while a capturing context is the current one.
    static STEAM_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn warnings() -> Vec<String> {
        STEAM_LOG
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.contains("Simulating reflections"))
            .cloned()
            .collect()
    }

    /// A simulator with room for one reflecting source, set up as `SteamAudio::new` does it.
    fn simulator(context: &Context) -> Simulator {
        let audio_settings = AudioSettings {
            sampling_rate: 48_000,
            frame_size: 256,
        };
        let settings = SimulationSettings::new(&audio_settings)
            .with_direct(DirectSimulationSettings {
                max_num_occlusion_samples: 1,
            })
            .with_reflections(SteamReflectionsSettings::Convolution(ConvolutionSettings {
                max_num_rays: 16,
                num_diffuse_samples: 4,
                max_duration: 0.1,
                max_num_sources: 1,
                num_threads: 1,
                max_order: 1,
            }));
        Simulator::try_new(context, &settings).expect("simulator")
    }

    /// An empty scene, committed to the simulator.
    fn empty_scene(context: &Context, simulator: &mut Simulator) -> Scene {
        let scene = Scene::try_new(context, RayTracerSettings::Default).expect("scene");
        simulator.try_set_scene(&scene).expect("scene set");
        simulator.commit();
        scene
    }

    fn reflecting_source(simulator: &Simulator) -> Source {
        Source::try_new(
            simulator,
            SimulationFlags::DIRECT | SimulationFlags::REFLECTIONS,
        )
        .expect("source")
    }

    /// The listener at the origin; reflections traced cheaply.
    fn shared() -> SimulationSharedInputs {
        SimulationSharedInputs::new(coordinate_system(&GlobalTransform::default()))
            .with_reflections(ReflectionsSharedInputs {
                num_rays: 16,
                num_bounces: 1,
                duration: 0.1,
                order: 1,
                irradiance_min_distance: 1.0,
            })
    }

    /// The inputs of a source `x` metres to the right of the listener.
    fn source_frame(entity: Entity, x: f32, reflections: bool) -> SourceFrame {
        let transform = GlobalTransform::from(Transform::from_xyz(x, 0.0, 0.0));
        SourceFrame {
            entity,
            inputs: SimulationInputs {
                source: coordinate_system(&transform),
                parameters: SimulationParameters {
                    direct: Some(SpatialSource::default().direct_parameters()),
                    reflections: reflections.then(|| ConvolutionParameters::default().into()),
                    ..Default::default()
                },
            },
            reflections,
        }
    }

    /// A frame in which `wanted` reflects and `other` does not.
    fn frame(wanted: Entity, other: Entity) -> Frame {
        Frame {
            shared: shared(),
            sources: vec![
                source_frame(wanted, 1.0, true),
                source_frame(other, 5.0, false),
            ],
        }
    }

    /// A frame in which `only` reflects: the other source has been dropped by the game.
    fn alone(only: Entity) -> Frame {
        Frame {
            shared: shared(),
            sources: vec![source_frame(only, 1.0, true)],
        }
    }

    /// Publishes frames from `make` until the thread published the results of `passes` more of
    /// them, at most a few seconds of wall-clock time.
    fn publish_passes(
        simulation: &Simulation,
        reflections: &ArcSwap<ReflectionsOutput>,
        passes: usize,
        mut make: impl FnMut() -> Frame,
    ) {
        let mut last = Arc::as_ptr(&reflections.load());
        let mut published = 0;
        let deadline = Instant::now() + Duration::from_secs(10);
        while published < passes {
            assert!(
                Instant::now() < deadline,
                "the reflections pass did not run in time"
            );
            simulation.publish(make());
            std::thread::sleep(Duration::from_millis(5));
            let current = Arc::as_ptr(&reflections.load());
            if current != last {
                last = current;
                published += 1;
            }
        }
    }

    /// Steam Audio simulates a source's reflections until it is given inputs without them. When a
    /// nearer source takes its place in `max_sources`, or the game drops it, the thread has to
    /// take it out of the pass — otherwise the library counts it against the maximum, which it
    /// reports on every pass.
    #[test]
    fn a_source_that_leaves_the_budget_leaves_the_reflections_pass() {
        let capturing =
            ContextSettings::new().with_log_callback(log_callback!(|_level, message| {
                STEAM_LOG.lock().unwrap().push(message.to_owned());
            }));
        let (first, second) = (
            Entity::from_raw_u32(1).unwrap(),
            Entity::from_raw_u32(2).unwrap(),
        );

        // Control: two sources switched on against room for one is what Steam Audio warns about.
        // The library keeps one logger for the whole process, so a context created elsewhere in
        // this test binary replaces the callback; a fresh context puts it back.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let context = Context::try_new(&capturing).expect("context");
            let mut sim = simulator(&context);
            empty_scene(&context, &mut sim);
            let sources = [reflecting_source(&sim), reflecting_source(&sim)];
            for (source, entity) in sources.iter().zip([first, second]) {
                sim.try_add_source(source).expect("source added");
                source
                    .set_inputs_subset(
                        SimulationFlags::REFLECTIONS,
                        &source_frame(entity, 1.0, true).inputs,
                    )
                    .expect("inputs");
            }
            sim.commit();
            sim.set_shared_inputs(SimulationFlags::REFLECTIONS, &shared())
                .expect("shared inputs");
            sim.run_reflections().expect("reflections pass");
            if !warnings().is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Steam Audio's warning was never logged: {:?}",
                *STEAM_LOG.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // The threads: the first source reflects until the second one takes its place.
        let context = Context::try_new(&capturing).expect("context");
        let mut sim = simulator(&context);
        let scene = empty_scene(&context, &mut sim);
        let simulation =
            Simulation::spawn(sim.clone(), scene.clone(), true).expect("simulation threads");
        simulation.command(Command::AddSource(first, reflecting_source(&sim)));
        simulation.command(Command::AddSource(second, reflecting_source(&sim)));
        let reflections = simulation.outputs().reflections.expect("reflections on");
        let simulated = |entity| reflections.load().0.contains_key(&entity);

        publish_passes(&simulation, &reflections, 3, || frame(first, second));
        assert!(
            simulated(first) && !simulated(second),
            "only the first source is simulated"
        );
        let logged = warnings().len();

        // A nearer source takes its place.
        publish_passes(&simulation, &reflections, 3, || frame(second, first));
        assert!(simulated(second) && !simulated(first));
        let since = warnings()[logged..].to_vec();
        assert!(
            since.is_empty(),
            "the first source stayed in the reflections pass: {since:?}"
        );

        // The game drops a source the simulator still holds: the direct thread removes it with
        // its next commit, which this pass need not wait for.
        publish_passes(&simulation, &reflections, 3, || frame(first, second));
        assert!(simulated(first) && !simulated(second));
        let logged = warnings().len();
        publish_passes(&simulation, &reflections, 3, || alone(second));
        assert!(simulated(second) && !simulated(first));
        let since = warnings()[logged..].to_vec();
        assert!(
            since.is_empty(),
            "a dropped source stayed in the reflections pass: {since:?}"
        );
    }
}
