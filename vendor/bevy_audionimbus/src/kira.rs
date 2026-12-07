//! Playback through kira: a mixer-track effect that spatialises everything on the track.
//!
//! Give each [`SpatialSource`](crate::source::SpatialSource) a sub-track of its own and put a
//! [`SpatialEffectBuilder`] on it; every sound played on that track is downmixed to mono and
//! rendered binaurally from the source's position:
//!
//! ```no_run
//! # use bevy::prelude::*;
//! # use bevy_audionimbus::prelude::*;
//! # fn f(engine: &SteamAudio, handle: &SpatialSourceHandle, manager: &mut kira::AudioManager) {
//! let effect = SpatialEffectBuilder::new(engine.processor(handle).unwrap());
//! let track = manager
//!     .add_sub_track(kira::track::TrackBuilder::new().with_effect(effect))
//!     .unwrap();
//! # }
//! ```
//!
//! Steam Audio replaces kira's own spatial tracks for such a source: use a plain sub-track, not
//! a spatial one, or the sound is panned twice.
//!
//! The mixer has to run at
//! [`SteamAudioSettings::sampling_rate`](crate::SteamAudioSettings::sampling_rate): the HRTF and
//! the convolution are built for one rate. On a mismatch the effect logs an error once and passes
//! the audio through unchanged.

use kira::Frame;
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

use crate::processor::SpatialProcessor;

/// Builds a [`SpatialEffect`] around a source's processor.
pub struct SpatialEffectBuilder {
    processor: SpatialProcessor,
    sampling_rate: u32,
}

impl SpatialEffectBuilder {
    /// The effect for the source `processor` belongs to.
    pub fn new(processor: SpatialProcessor) -> Self {
        let sampling_rate = processor.sampling_rate();
        Self {
            processor,
            sampling_rate,
        }
    }
}

impl EffectBuilder for SpatialEffectBuilder {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        (
            Box::new(SpatialEffect {
                processor: self.processor,
                expected_rate: self.sampling_rate,
                bypass: false,
                mono: Vec::new(),
                stereo: Vec::new(),
            }),
            (),
        )
    }
}

/// The kira effect; see the [module docs](self).
pub struct SpatialEffect {
    processor: SpatialProcessor,
    expected_rate: u32,
    bypass: bool,
    mono: Vec<f32>,
    stereo: Vec<f32>,
}

impl SpatialEffect {
    fn check_rate(&mut self, sample_rate: u32) {
        self.bypass = sample_rate != self.expected_rate;
        if self.bypass {
            bevy::log::error!(
                "kira mixes at {sample_rate} Hz but Steam Audio was set up for {} Hz; \
                 the track plays unspatialised",
                self.expected_rate
            );
        }
        self.processor.reset();
    }
}

impl Effect for SpatialEffect {
    fn init(&mut self, sample_rate: u32, internal_buffer_size: usize) {
        self.mono = vec![0.0; internal_buffer_size];
        self.stereo = vec![0.0; internal_buffer_size * 2];
        self.check_rate(sample_rate);
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.check_rate(sample_rate);
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        if self.bypass {
            return;
        }
        // kira never hands out more than `internal_buffer_size` frames; chunk anyway so a
        // larger block cannot make the audio thread allocate.
        let chunk = self.mono.len().max(1);
        for frames in input.chunks_mut(chunk) {
            let n = frames.len();
            for (mono, frame) in self.mono[..n].iter_mut().zip(frames.iter()) {
                *mono = 0.5 * (frame.left + frame.right);
            }
            self.processor
                .process(&self.mono[..n], &mut self.stereo[..n * 2]);
            for (frame, out) in frames.iter_mut().zip(self.stereo.as_chunks::<2>().0) {
                *frame = Frame::new(out[0], out[1]);
            }
        }
    }
}
