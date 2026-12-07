#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]

pub mod engine;
pub mod error;
pub mod geometry;
pub mod material;
pub mod processor;
pub mod settings;
mod shared;
mod sim;
pub mod source;
mod systems;

#[cfg(feature = "bevy_audio")]
#[cfg_attr(docsrs, doc(cfg(feature = "bevy_audio")))]
pub mod bevy_audio;

#[cfg(feature = "kira")]
#[cfg_attr(docsrs, doc(cfg(feature = "kira")))]
pub mod kira;

#[cfg(feature = "firewheel")]
#[cfg_attr(docsrs, doc(cfg(feature = "firewheel")))]
pub mod firewheel;

/// The audionimbus version this crate is built on, for using it directly.
pub use audionimbus;

pub use engine::{ProcessorFactory, SteamAudio};
pub use error::SteamAudioError;
pub use settings::{ReflectionsSettings, SteamAudioSettings};

use bevy::prelude::*;
use bevy::transform::TransformSystems;

/// The common imports.
pub mod prelude {
    #[cfg(feature = "bevy_audio")]
    pub use crate::bevy_audio::SpatialAudioPlayer;
    #[cfg(feature = "firewheel")]
    pub use crate::firewheel::{SteamAudioNode, SteamAudioNodeAppExt};
    #[cfg(feature = "kira")]
    pub use crate::kira::SpatialEffectBuilder;
    pub use crate::{
        ProcessorFactory, ReflectionsSettings, SteamAudio, SteamAudioPlugin, SteamAudioSettings,
        SteamAudioSystems,
        geometry::{AcousticMesh, AcousticShape},
        material::AcousticMaterial,
        processor::SpatialProcessor,
        source::{
            Directivity, DistanceAttenuation, Occlusion, SpatialListener, SpatialSource,
            SpatialSourceHandle,
        },
    };
}

/// Steam Audio for the app.
///
/// Inserts the [`SteamAudio`] resource, keeps its acoustic scene in step with every
/// [`AcousticMesh`](geometry::AcousticMesh) and publishes the
/// [`SpatialListener`](source::SpatialListener) and all
/// [`SpatialSource`](source::SpatialSource)s to the simulation threads after transform
/// propagation in [`PostUpdate`]. With the `bevy_audio` feature it also plays
/// [`SpatialAudioPlayer`](bevy_audio::SpatialAudioPlayer)s; that part needs Bevy's
/// `AudioPlugin`, which it adds the source type to if present. With the `firewheel` feature it
/// binds [`SteamAudioNode`](firewheel::SteamAudioNode)s to their sources.
///
/// If Steam Audio cannot be set up (the library is missing, the settings are rejected) the
/// plugin logs the error and stays inert: the game runs, without spatial audio.
#[derive(Default)]
pub struct SteamAudioPlugin {
    /// The setup; see [`SteamAudioSettings`].
    pub settings: SteamAudioSettings,
}

impl SteamAudioPlugin {
    /// The plugin with `settings`.
    pub fn new(settings: SteamAudioSettings) -> Self {
        Self { settings }
    }
}

/// The plugin's systems, all in [`PostUpdate`] after transform propagation.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SteamAudioSystems {
    /// Acoustic meshes are added to, rebuilt in and removed from the scene.
    Geometry,
    /// New sources are created in the simulator.
    Register,
    /// Listener and sources are handed to the simulation threads.
    Publish,
    /// Backends start playback of newly ready sources.
    Playback,
}

impl Plugin for SteamAudioPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(self.settings.clone());
        let engine = match SteamAudio::new(&self.settings) {
            Ok(engine) => engine,
            Err(error) => {
                error!("Steam Audio could not be set up, spatial audio is off: {error}");
                return;
            }
        };
        info!(
            "Steam Audio at {} Hz, {} samples a frame, reflections {}",
            self.settings.sampling_rate,
            self.settings.frame_size,
            if self.settings.reflections.is_some() {
                "on"
            } else {
                "off"
            },
        );
        app.insert_resource(engine)
            .add_message::<AssetEvent<Mesh>>()
            .configure_sets(
                PostUpdate,
                (
                    SteamAudioSystems::Geometry,
                    SteamAudioSystems::Register,
                    SteamAudioSystems::Publish,
                    SteamAudioSystems::Playback,
                )
                    .chain()
                    .after(TransformSystems::Propagate),
            )
            .add_observer(systems::insert_source_handle)
            .add_observer(systems::remove_source)
            .add_observer(geometry::remove_geometry)
            .add_systems(
                PostUpdate,
                (
                    geometry::sync_geometry.in_set(SteamAudioSystems::Geometry),
                    systems::register_sources.in_set(SteamAudioSystems::Register),
                    systems::publish.in_set(SteamAudioSystems::Publish),
                ),
            );

        #[cfg(feature = "bevy_audio")]
        bevy_audio::build(app);
        #[cfg(feature = "firewheel")]
        firewheel::build(app);
    }
}
