//! Sound sources and the listener.

use audionimbus::{
    AirAbsorptionModel, DirectSimulationParameters, Directivity as SteamDirectivity,
    DistanceAttenuationModel, OcclusionAlgorithm, TransmissionParameters,
};
use bevy::prelude::*;

use crate::shared::SharedSource;

/// The ear of the scene. Exactly one entity should carry it; its [`GlobalTransform`] is where
/// and which way the player hears.
///
/// With none, the simulation keeps its last state; with several, the first one a query yields
/// wins and a warning is logged.
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component, Default)]
#[require(Transform)]
pub struct SpatialListener;

/// A point that emits sound, simulated by Steam Audio.
///
/// The component describes *what* is simulated. The sound itself is played by a backend: a
/// [`SpatialAudioPlayer`](crate::bevy_audio::SpatialAudioPlayer) next to it, a
/// [`SpatialEffectBuilder`](crate::kira::SpatialEffectBuilder) on a kira track, or a
/// [`SpatialProcessor`](crate::processor::SpatialProcessor) driven by hand. All of them find the
/// source through its [`SpatialSourceHandle`], which is inserted alongside as soon as the
/// component is added.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default)]
#[require(Transform)]
pub struct SpatialSource {
    /// How loudness falls with distance.
    pub distance_attenuation: DistanceAttenuation,
    /// Whether high frequencies fade faster with distance than low ones, as they do in air.
    pub air_absorption: bool,
    /// Whether geometry between source and listener muffles the sound.
    pub occlusion: Occlusion,
    /// Whether an occluded sound is heard through the occluder, filtered by its material's
    /// transmission. Only takes effect with occlusion on.
    pub transmission: bool,
    /// Which way the source radiates. `None` is omnidirectional.
    pub directivity: Option<Directivity>,
    /// Whether the source gets ray-traced reflections. Needs
    /// [`SteamAudioSettings::reflections`](crate::SteamAudioSettings::reflections); without it
    /// the flag is ignored.
    pub reflections: bool,
    /// Linear gain of the direct path.
    pub direct_gain: f32,
    /// Linear gain of the reflections.
    pub reflections_gain: f32,
    /// 0 plays the direct path unspatialised (a plain stereo copy), 1 fully binaural.
    pub spatial_blend: f32,
    /// Bilinear HRTF interpolation, smoother for moving sources and twice as expensive as
    /// nearest-neighbour.
    pub bilinear_hrtf: bool,
}

impl Default for SpatialSource {
    fn default() -> Self {
        Self {
            distance_attenuation: DistanceAttenuation::default(),
            air_absorption: true,
            occlusion: Occlusion::Raycast,
            transmission: true,
            directivity: None,
            reflections: false,
            direct_gain: 1.0,
            reflections_gain: 1.0,
            spatial_blend: 1.0,
            bilinear_hrtf: true,
        }
    }
}

impl SpatialSource {
    /// A source with reflections on.
    pub fn with_reflections(mut self) -> Self {
        self.reflections = true;
        self
    }

    /// The [`DirectTerms`](crate::shared::DirectTerms) bits of this source.
    pub(crate) fn direct_terms(&self) -> u8 {
        use crate::shared::DirectTerms;
        let mut terms = 0;
        if self.distance_attenuation != DistanceAttenuation::Off {
            terms |= DirectTerms::DISTANCE;
        }
        if self.air_absorption {
            terms |= DirectTerms::AIR;
        }
        if self.directivity.is_some() {
            terms |= DirectTerms::DIRECTIVITY;
        }
        if self.occlusion != Occlusion::Off {
            terms |= DirectTerms::OCCLUSION;
            if self.transmission {
                terms |= DirectTerms::TRANSMISSION;
            }
        }
        terms
    }

    pub(crate) fn direct_parameters(&self) -> DirectSimulationParameters {
        let mut parameters = DirectSimulationParameters::new();
        if let Some(model) = self.distance_attenuation.model() {
            parameters = parameters.with_distance_attenuation(model);
        }
        if self.air_absorption {
            parameters = parameters.with_air_absorption(AirAbsorptionModel::Default);
        }
        if let Some(directivity) = self.directivity {
            parameters = parameters.with_directivity(directivity.into());
        }
        if let Some(algorithm) = self.occlusion.algorithm() {
            let mut occlusion = audionimbus::Occlusion::new(algorithm);
            if self.transmission {
                occlusion = occlusion.with_transmission(TransmissionParameters {
                    num_transmission_rays: 3,
                });
            }
            parameters = parameters.with_occlusion(occlusion);
        }
        parameters
    }
}

/// How loudness falls with distance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub enum DistanceAttenuation {
    /// Steam Audio's default: inverse distance from one metre on.
    #[default]
    Default,
    /// Inverse distance, constant inside `min_distance` metres.
    InverseDistance {
        /// Radius in metres inside which the source does not get louder.
        min_distance: f32,
    },
    /// No attenuation; the backend sets the level.
    Off,
}

impl DistanceAttenuation {
    fn model(self) -> Option<DistanceAttenuationModel> {
        match self {
            Self::Default => Some(DistanceAttenuationModel::Default),
            Self::InverseDistance { min_distance } => {
                Some(DistanceAttenuationModel::InverseDistance { min_distance })
            }
            Self::Off => None,
        }
    }
}

/// How geometry between source and listener is detected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub enum Occlusion {
    /// No occlusion.
    Off,
    /// One ray from the source to the listener: blocked or not.
    #[default]
    Raycast,
    /// The source as a sphere sampled by several rays, so a sound fades in as it comes round a
    /// corner instead of switching.
    Volumetric {
        /// Radius of the sphere in metres.
        radius: f32,
        /// Rays traced; capped at
        /// [`SteamAudioSettings::max_occlusion_samples`](crate::SteamAudioSettings::max_occlusion_samples).
        samples: u32,
    },
}

impl Occlusion {
    fn algorithm(self) -> Option<OcclusionAlgorithm> {
        match self {
            Self::Off => None,
            Self::Raycast => Some(OcclusionAlgorithm::Raycast),
            Self::Volumetric { radius, samples } => Some(OcclusionAlgorithm::Volumetric {
                radius,
                num_occlusion_samples: samples,
            }),
        }
    }

    /// The occlusion with its sample count capped at `max_samples`.
    pub(crate) fn capped(self, max_samples: u32) -> Self {
        match self {
            Self::Volumetric { radius, samples } => Self::Volumetric {
                radius,
                samples: samples.clamp(1, max_samples.max(1)),
            },
            other => other,
        }
    }
}

/// A weighted dipole radiation pattern: `(1 − weight) + weight · cos θ`, raised to `power`.
///
/// `weight` 0 is omnidirectional, 0.5 a cardioid, 1 a figure eight; a higher `power` narrows
/// the lobe. θ is measured from the source's forward (−z) axis.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Directivity {
    /// Blend between omnidirectional (0) and dipole (1).
    pub weight: f32,
    /// Sharpness of the pattern.
    pub power: f32,
}

impl From<Directivity> for SteamDirectivity {
    fn from(directivity: Directivity) -> Self {
        SteamDirectivity::WeightedDipole {
            weight: directivity.weight,
            power: directivity.power,
        }
    }
}

/// The handle a playback backend spatialises a [`SpatialSource`] through.
///
/// Inserted next to every `SpatialSource` the moment it is added. Cheap to clone and `Send`, so
/// it can be moved to the audio thread; hand it to
/// [`SteamAudio::processor`](crate::SteamAudio::processor).
#[derive(Component, Clone, Debug)]
pub struct SpatialSourceHandle(pub(crate) SharedSource);

impl SpatialSourceHandle {
    /// The entity of the source.
    pub fn entity(&self) -> Entity {
        self.0.entity
    }

    /// Unit vector from the listener to the source in the listener's frame, as last published.
    pub fn direction(&self) -> Vec3 {
        self.0.direction.load()
    }
}
