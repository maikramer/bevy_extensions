//! Plugin-wide configuration.

use bevy::prelude::*;

/// How Steam Audio is set up.
///
/// Read once, when [`SteamAudioPlugin`](crate::SteamAudioPlugin) builds: the sampling rate and
/// the frame size are baked into the HRTF and into every effect, and which simulations run is
/// decided when the simulator is created. Changing the resource afterwards has no effect.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct SteamAudioSettings {
    /// Sampling rate in Hz the effects run at.
    ///
    /// Has to match the rate the playback backend mixes at. `bevy_audio` sources are resampled to
    /// it on the way in; a kira mixer has to run at it (see [`crate::kira`]).
    pub sampling_rate: u32,
    /// Samples per channel Steam Audio processes at once.
    ///
    /// Every spatialised source is delayed by one frame, so this is the added latency:
    /// 512 samples at 48 kHz are 10.7 ms.
    pub frame_size: u32,
    /// Upper bound of [`Occlusion::Volumetric`](crate::source::Occlusion::Volumetric) samples a
    /// source may ask for.
    pub max_occlusion_samples: u32,
    /// Overall volume of the HRTF, linear.
    pub hrtf_volume: f32,
    /// Per-source reflections (a convolution reverb whose impulse response is ray traced through
    /// the [`AcousticMesh`](crate::geometry::AcousticMesh)es). `None` runs direct sound only —
    /// distance, air absorption, directivity, occlusion and transmission — which is cheap.
    pub reflections: Option<ReflectionsSettings>,
}

impl Default for SteamAudioSettings {
    fn default() -> Self {
        Self {
            sampling_rate: 48_000,
            frame_size: 512,
            max_occlusion_samples: 32,
            hrtf_volume: 1.0,
            reflections: None,
        }
    }
}

impl SteamAudioSettings {
    /// The settings with values Steam Audio (or the real-time path) cannot take clamped, each with
    /// a warning.
    pub(crate) fn validated(&self) -> Self {
        let mut settings = self.clone();
        if settings.frame_size == 0 {
            bevy::log::warn!("SteamAudioSettings::frame_size 0 raised to 1");
            settings.frame_size = 1;
        }
        if let Some(reflections) = &mut settings.reflections {
            // Order 3 is 16 ambisonic channels, the most an audio buffer describes without a heap
            // allocation in the audio callback — and more than games use.
            if !(1..=3).contains(&reflections.ambisonics_order) {
                let order = reflections.ambisonics_order.clamp(1, 3);
                bevy::log::warn!(
                    "ReflectionsSettings::ambisonics_order {} clamped to {order}",
                    reflections.ambisonics_order
                );
                reflections.ambisonics_order = order;
            }
        }
        settings
    }

    /// The settings with reflections turned on at their defaults.
    pub fn with_reflections(mut self) -> Self {
        self.reflections = Some(ReflectionsSettings::default());
        self
    }
}

/// Ray tracing and convolution budget of the reflections simulation.
#[derive(Clone, Debug, PartialEq)]
pub struct ReflectionsSettings {
    /// Rays traced from the listener per simulation run.
    pub num_rays: u32,
    /// Bounces each ray is followed through.
    pub num_bounces: u32,
    /// Length of the impulse response in seconds — the longest reverb tail that can be heard.
    pub duration: f32,
    /// Ambisonics order of the impulse response, 1 – 3. 1 (four channels) is what Steam Audio
    /// recommends for games; every order more costs a convolution per extra channel.
    pub ambisonics_order: u32,
    /// Sources that can have reflections at the same time.
    pub max_sources: u32,
    /// Threads the ray tracer uses inside one simulation run.
    pub num_threads: u32,
    /// Directions sampled when a ray hits a diffuse surface.
    pub num_diffuse_samples: u32,
    /// Distance in metres below which the energy a surface receives stops rising (avoids the
    /// singularity of a source right next to a wall).
    pub irradiance_min_distance: f32,
}

impl Default for ReflectionsSettings {
    fn default() -> Self {
        Self {
            num_rays: 4096,
            num_bounces: 16,
            duration: 1.5,
            ambisonics_order: 1,
            max_sources: 16,
            num_threads: 2,
            num_diffuse_samples: 32,
            irradiance_min_distance: 1.0,
        }
    }
}

impl ReflectionsSettings {
    /// Channels of the impulse response: `(order + 1)²`.
    pub fn ambisonics_channels(&self) -> u32 {
        audionimbus::num_ambisonics_channels(self.ambisonics_order)
    }

    /// Length of the impulse response in samples.
    pub fn impulse_response_size(&self, sampling_rate: u32) -> u32 {
        (self.duration * sampling_rate as f32).ceil() as u32
    }
}
