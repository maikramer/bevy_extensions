//! The Steam Audio context, scene and simulation threads.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use audionimbus::dynamic::{
    ReflectionsSettings as SteamReflectionsSettings, Scene, SimulationSettings, Simulator,
};
use audionimbus::{
    AudioSettings, Context, ConvolutionSettings, DirectEffectParams, DirectSimulationSettings,
    Hrtf, HrtfSettings, RayTracerSettings,
};
use bevy::prelude::*;

use crate::error::SteamAudioError;
use crate::processor::SpatialProcessor;
use crate::settings::SteamAudioSettings;
use crate::shared::{ListenerState, SharedListener, SharedSource, SourceRegistry};
use crate::sim::{Outputs, Simulation};
use crate::source::SpatialSourceHandle;

/// Everything a [`SpatialProcessor`] needs, detached from the ECS.
///
/// `Clone + Send + Sync`: keep one wherever processors are built off the main thread (a
/// `bevy_audio` decoder, a kira track builder in a loading task).
#[derive(Clone)]
pub struct ProcessorFactory {
    pub(crate) context: Context,
    pub(crate) hrtf: Hrtf,
    pub(crate) audio_settings: AudioSettings,
    pub(crate) settings: SteamAudioSettings,
    pub(crate) outputs: Outputs,
    pub(crate) listener: SharedListener,
    pub(crate) sources: SourceRegistry,
}

impl ProcessorFactory {
    /// A processor for one source.
    ///
    /// Builds the source's effects — allocates, so call it outside the audio callback.
    pub fn processor(
        &self,
        source: &SpatialSourceHandle,
    ) -> Result<SpatialProcessor, SteamAudioError> {
        SpatialProcessor::new(self, source.0.clone())
    }

    /// A processor that looks its source up by entity instead of holding it, for a backend that
    /// reuses one processor for one sound after another (a pooled sampler): bind it with
    /// [`SpatialProcessor::set_source`], on the audio thread if need be. It plays silence while
    /// unbound or while its entity has no registered [`SpatialSource`](crate::source::SpatialSource).
    ///
    /// Builds the effects — allocates, so call it outside the audio callback.
    pub fn processor_for_entity(
        &self,
        source: Option<Entity>,
    ) -> Result<SpatialProcessor, SteamAudioError> {
        SpatialProcessor::by_entity(self, source)
    }

    /// Whether both factories belong to the same [`SteamAudio`].
    pub fn same_engine(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.sources, &other.sources)
    }

    /// Sampling rate the processors run at.
    pub fn sampling_rate(&self) -> u32 {
        self.audio_settings.sampling_rate
    }

    /// Samples per channel processed at once, which is also the added latency.
    pub fn frame_size(&self) -> u32 {
        self.audio_settings.frame_size
    }
}

/// A source as the game thread knows it.
pub(crate) struct RegisteredSource {
    pub(crate) state: crate::shared::SharedSource,
    /// Whether the simulator source was created with reflections.
    pub(crate) reflections: bool,
}

/// The running Steam Audio instance.
///
/// Inserted by [`SteamAudioPlugin`](crate::SteamAudioPlugin). Owns the Steam Audio context,
/// the HRTF, the acoustic scene and the simulation threads: direct sound on one thread,
/// reflections (when enabled) on another, both running once per published frame. Dropping the
/// resource stops both.
#[derive(Resource)]
pub struct SteamAudio {
    pub(crate) factory: ProcessorFactory,
    /// For creating static meshes; the direct thread owns adding them to the scene.
    pub(crate) scene: Scene,
    /// For creating sources; the direct thread owns adding them to the simulator.
    pub(crate) simulator: Simulator,
    pub(crate) simulation: Simulation,
    /// Entities whose [`AcousticMesh`](crate::geometry::AcousticMesh) has been built (possibly
    /// into no triangles at all).
    pub(crate) meshes: HashSet<Entity>,
    /// Entities whose [`SpatialSource`](crate::source::SpatialSource) has a simulator source.
    pub(crate) sources: HashMap<Entity, RegisteredSource>,
    /// Superseded [`ProcessorFactory::sources`] maps, kept alive so the audio thread never frees
    /// one.
    pub(crate) retired_registries: VecDeque<Arc<HashMap<Entity, SharedSource>>>,
    /// Whether [`ProcessorFactory::sources`] lags behind `sources`. Published once a frame, by
    /// `register_sources`: the keep-alive above assumes at most one swap per frame.
    pub(crate) registry_dirty: bool,
}

impl SteamAudio {
    /// Sets up Steam Audio and starts the simulation threads.
    pub fn new(settings: &SteamAudioSettings) -> Result<Self, SteamAudioError> {
        let settings = &settings.validated();
        let context = Context::default();
        let audio_settings = AudioSettings {
            sampling_rate: settings.sampling_rate,
            frame_size: settings.frame_size,
        };
        let hrtf = Hrtf::try_new(
            &context,
            &audio_settings,
            &HrtfSettings {
                volume: settings.hrtf_volume,
                ..HrtfSettings::default()
            },
        )?;

        let mut simulation_settings =
            SimulationSettings::new(&audio_settings).with_direct(DirectSimulationSettings {
                max_num_occlusion_samples: settings.max_occlusion_samples.max(1),
            });
        if let Some(reflections) = &settings.reflections {
            simulation_settings = simulation_settings.with_reflections(
                SteamReflectionsSettings::Convolution(ConvolutionSettings {
                    max_num_rays: reflections.num_rays,
                    num_diffuse_samples: reflections.num_diffuse_samples,
                    max_duration: reflections.duration,
                    max_num_sources: reflections.max_sources,
                    num_threads: reflections.num_threads,
                    max_order: reflections.ambisonics_order,
                }),
            );
        }

        let mut simulator = Simulator::try_new(&context, &simulation_settings)?;
        let scene = Scene::try_new(&context, RayTracerSettings::Default)?;
        simulator.try_set_scene(&scene)?;
        simulator.commit();

        let simulation = Simulation::spawn(
            simulator.clone(),
            scene.clone(),
            settings.reflections.is_some(),
        )
        .map_err(|error| SteamAudioError::Thread(error.to_string()))?;
        let outputs = simulation.outputs();

        Ok(Self {
            factory: ProcessorFactory {
                context,
                hrtf,
                audio_settings,
                settings: settings.clone(),
                outputs,
                listener: Arc::new(ListenerState::default()),
                sources: Arc::default(),
            },
            scene,
            simulator,
            simulation,
            meshes: HashSet::new(),
            sources: HashMap::new(),
            retired_registries: VecDeque::new(),
            registry_dirty: false,
        })
    }

    /// A processor for one source; see [`ProcessorFactory::processor`].
    pub fn processor(
        &self,
        source: &SpatialSourceHandle,
    ) -> Result<SpatialProcessor, SteamAudioError> {
        self.factory.processor(source)
    }

    /// A detached factory for building processors elsewhere.
    pub fn processor_factory(&self) -> ProcessorFactory {
        self.factory.clone()
    }

    /// The settings Steam Audio was set up with.
    pub fn settings(&self) -> &SteamAudioSettings {
        &self.factory.settings
    }

    /// The Steam Audio context, for using audionimbus directly alongside the plugin.
    pub fn context(&self) -> &Context {
        &self.factory.context
    }

    /// The HRTF the processors render with.
    pub fn hrtf(&self) -> &Hrtf {
        &self.factory.hrtf
    }

    /// The latest direct-sound result for a source: distance attenuation, air absorption,
    /// directivity, occlusion and transmission, as the processors apply them. `None` until the
    /// direct simulation has run with the source.
    pub fn direct_params(&self, source: Entity) -> Option<DirectEffectParams> {
        let terms =
            self.sources
                .get(&source)
                .map_or(crate::shared::DirectTerms::ALL, |registered| {
                    registered
                        .state
                        .direct_terms
                        .load(std::sync::atomic::Ordering::Relaxed)
                });
        self.factory
            .outputs
            .direct
            .load()
            .get(&source)
            .cloned()
            .map(|params| crate::shared::DirectTerms::filter(terms, params))
    }

    /// Publishes the registered sources to processors that look theirs up by entity.
    pub(crate) fn publish_registry(&mut self) {
        self.registry_dirty = false;
        let registry = self
            .sources
            .iter()
            .map(|(entity, registered)| (*entity, registered.state.clone()))
            .collect();
        crate::sim::publish_output(
            &self.factory.sources,
            &mut self.retired_registries,
            registry,
        );
    }

    /// Number of entities whose acoustic meshes have been built.
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// Whether reflections are simulated.
    pub fn reflections_enabled(&self) -> bool {
        self.factory.outputs.reflections.is_some()
    }

    /// Pauses the simulation threads (a loading screen, a pause menu). Processors keep playing
    /// with the last results.
    pub fn pause(&self) {
        self.simulation.set_paused(true);
    }

    /// Resumes the simulation threads.
    pub fn resume(&self) {
        self.simulation.set_paused(false);
    }
}
