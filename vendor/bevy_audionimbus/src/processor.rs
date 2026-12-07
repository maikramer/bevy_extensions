//! The per-source DSP chain: Steam Audio's simulation results applied to samples.

use audionimbus::dynamic::{ReflectionAlgorithm, ReflectionEffect};
use audionimbus::{
    AmbisonicsDecodeEffect, AmbisonicsDecodeEffectParams, AmbisonicsDecodeEffectSettings,
    AudioBufferMut, AudioBufferRef, BinauralEffect, BinauralEffectParams, BinauralEffectSettings,
    DirectEffect, DirectEffectParams, DirectEffectSettings, Direction, Hrtf, HrtfInterpolation,
    ReflectionEffectSettings, Rendering, SpeakerLayout,
};

use crate::engine::ProcessorFactory;
use crate::error::SteamAudioError;
use crate::shared::{DirectTerms, SharedListener, SharedSource, SourceRegistry, SourceView};
use crate::sim::Outputs;

/// Spatialises one source: mono samples in, binaural stereo out.
///
/// Every frame of [`frame_size`](Self::frame_size) samples goes through Steam Audio's direct
/// effect (distance attenuation, air absorption, directivity, occlusion, transmission — as the
/// direct simulation last measured them), the binaural effect (HRTF towards the source's current
/// direction) and, with reflections on, a convolution with the source's ray-traced impulse
/// response decoded binaurally against the listener's orientation.
///
/// [`process`](Self::process) takes blocks of any length and returns them delayed by exactly one
/// frame. It does not allocate, lock or block, so it belongs in the audio callback; building it
/// does allocate, so that happens outside.
///
/// Until the direct simulation has seen the source once, the processor outputs silence: nobody
/// knows yet how loud the source is, and a far-away sound must not start at full level.
pub struct SpatialProcessor {
    source: Binding,
    /// The source as the last frame saw it, for the fade-out frame after it disappeared.
    last_view: SourceView,
    sampling_rate: u32,
    listener: SharedListener,
    outputs: Outputs,
    hrtf: Hrtf,
    frame_size: usize,
    direct_effect: DirectEffect,
    binaural_effect: BinauralEffect,
    reflections: Option<ReflectionPath>,
    /// Mono input collected towards the next frame.
    input: Vec<f32>,
    /// Interleaved stereo output of the last frame, read out while the next one fills.
    output: Vec<f32>,
    cursor: usize,
    direct_mono: Vec<f32>,
    /// Deinterleaved stereo: left channel, then right.
    direct_stereo: Vec<f32>,
    direct_gain: f32,
    reflections_gain: f32,
    /// The direct parameters of the last frame, for fading out when the source disappears.
    last_direct: Option<DirectEffectParams>,
    /// Whether the effects still hold state from an earlier time the source was audible.
    stale: bool,
}

/// How a processor finds its source.
enum Binding {
    /// Built for one source and never rebound.
    Fixed(SharedSource),
    /// Looked up by entity every frame; rebound with [`SpatialProcessor::set_source`].
    ByEntity {
        entity: Option<bevy::prelude::Entity>,
        registry: SourceRegistry,
    },
}

struct ReflectionPath {
    effect: ReflectionEffect,
    decode: AmbisonicsDecodeEffect,
    order: u32,
    channels: usize,
    impulse_response_len: usize,
    ambisonics: Vec<f32>,
    /// Deinterleaved stereo, like `direct_stereo`.
    stereo: Vec<f32>,
    /// Whether the last frame produced a tail that may still be ringing.
    active: bool,
}

impl SpatialProcessor {
    pub(crate) fn new(
        factory: &ProcessorFactory,
        source: SharedSource,
    ) -> Result<Self, SteamAudioError> {
        Self::with_binding(factory, Binding::Fixed(source))
    }

    pub(crate) fn by_entity(
        factory: &ProcessorFactory,
        entity: Option<bevy::prelude::Entity>,
    ) -> Result<Self, SteamAudioError> {
        Self::with_binding(
            factory,
            Binding::ByEntity {
                entity,
                registry: factory.sources.clone(),
            },
        )
    }

    fn with_binding(factory: &ProcessorFactory, source: Binding) -> Result<Self, SteamAudioError> {
        let context = &factory.context;
        let audio_settings = &factory.audio_settings;
        let frame_size = audio_settings.frame_size as usize;

        let direct_effect = DirectEffect::try_new(
            context,
            audio_settings,
            &DirectEffectSettings { num_channels: 1 },
        )?;
        let binaural_effect = BinauralEffect::try_new(
            context,
            audio_settings,
            &BinauralEffectSettings {
                hrtf: factory.hrtf.clone(),
            },
        )?;

        let reflections = match &factory.settings.reflections {
            Some(reflections) if factory.outputs.reflections.is_some() => {
                let channels = reflections.ambisonics_channels();
                let effect = ReflectionEffect::try_new(
                    context,
                    audio_settings,
                    &ReflectionEffectSettings {
                        impulse_response_size: reflections
                            .impulse_response_size(audio_settings.sampling_rate),
                        num_channels: channels,
                    },
                    ReflectionAlgorithm::Convolution,
                )?;
                let decode = AmbisonicsDecodeEffect::try_new(
                    context,
                    audio_settings,
                    &AmbisonicsDecodeEffectSettings {
                        speaker_layout: SpeakerLayout::Stereo,
                        hrtf: factory.hrtf.clone(),
                        max_order: reflections.ambisonics_order,
                        rendering: Rendering::Binaural,
                    },
                )?;
                Some(ReflectionPath {
                    effect,
                    decode,
                    order: reflections.ambisonics_order,
                    channels: channels as usize,
                    impulse_response_len: reflections
                        .impulse_response_size(audio_settings.sampling_rate)
                        as usize,
                    ambisonics: vec![0.0; frame_size * channels as usize],
                    stereo: vec![0.0; frame_size * 2],
                    active: false,
                })
            }
            _ => None,
        };

        // A fixed source starts on its current gains; one looked up by entity is not known yet
        // and ramps up from silence once it is.
        let (view, gains) = match &source {
            Binding::Fixed(state) => {
                let view = SourceView::load(state);
                (view, (view.direct_gain, view.reflections_gain))
            }
            Binding::ByEntity { entity, .. } => (
                SourceView::inactive(entity.unwrap_or(bevy::prelude::Entity::PLACEHOLDER)),
                (0.0, 0.0),
            ),
        };
        Ok(Self {
            direct_gain: gains.0,
            reflections_gain: gains.1,
            last_view: view,
            source,
            sampling_rate: audio_settings.sampling_rate,
            listener: factory.listener.clone(),
            outputs: factory.outputs.clone(),
            hrtf: factory.hrtf.clone(),
            frame_size,
            direct_effect,
            binaural_effect,
            reflections,
            input: vec![0.0; frame_size],
            output: vec![0.0; frame_size * 2],
            cursor: 0,
            direct_mono: vec![0.0; frame_size],
            direct_stereo: vec![0.0; frame_size * 2],
            last_direct: None,
            stale: false,
        })
    }

    /// Samples per frame, which is also the latency [`process`](Self::process) adds.
    pub fn frame_size(&self) -> usize {
        self.frame_size
    }

    /// Silent samples to feed after a sound has ended so everything it set ringing is heard:
    /// the frame in flight, the HRTF's own short tail, and the reverb's impulse response when
    /// reflections are on.
    pub fn tail_len(&self) -> usize {
        let impulse_response = self
            .reflections
            .as_ref()
            .map_or(0, |path| path.impulse_response_len);
        2 * self.frame_size + impulse_response
    }

    /// Sampling rate the processor expects, in Hz.
    pub fn sampling_rate(&self) -> u32 {
        self.sampling_rate
    }

    /// The entity of the source this processor renders.
    ///
    /// For a processor that looks its source up by entity
    /// ([`ProcessorFactory::processor_for_entity`]), the entity it is bound to, or
    /// [`Entity::PLACEHOLDER`](bevy::prelude::Entity::PLACEHOLDER) while unbound.
    pub fn entity(&self) -> bevy::prelude::Entity {
        match &self.source {
            Binding::Fixed(state) => state.entity,
            Binding::ByEntity { entity, .. } => {
                entity.unwrap_or(bevy::prelude::Entity::PLACEHOLDER)
            }
        }
    }

    /// Rebinds a processor that looks its source up by entity, and clears it if the source
    /// changed: the new sound starts from fresh effects instead of the old one's tail. Does
    /// nothing on a processor built for a fixed source.
    pub fn set_source(&mut self, source: Option<bevy::prelude::Entity>) {
        if let Binding::ByEntity { entity, .. } = &mut self.source
            && *entity != source
        {
            *entity = source;
            self.reset();
            // The new source ramps up from silence on its first frame, like a returning one.
            self.direct_gain = 0.0;
            self.reflections_gain = 0.0;
            self.last_view =
                SourceView::inactive(source.unwrap_or(bevy::prelude::Entity::PLACEHOLDER));
        }
    }

    /// The source as it stands now: loaded fresh, or the last view if it has disappeared from
    /// the registry (so its fade-out frame keeps its direction), with `active` cleared.
    fn view(&mut self) -> SourceView {
        let loaded = match &self.source {
            Binding::Fixed(state) => Some(SourceView::load(state)),
            Binding::ByEntity { entity, registry } => entity.and_then(|entity| {
                registry
                    .load()
                    .get(&entity)
                    .map(|state| SourceView::load(state))
            }),
        };
        let view = loaded.unwrap_or(SourceView {
            active: false,
            ..self.last_view
        });
        self.last_view = view;
        view
    }

    /// Spatialises `input` (mono) into `output` (interleaved stereo, twice as long).
    ///
    /// # Panics
    ///
    /// If `output.len() != 2 * input.len()`.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        assert_eq!(
            output.len(),
            input.len() * 2,
            "SpatialProcessor::process needs two output samples (L, R) per input sample"
        );
        for (sample, out) in input.iter().zip(output.as_chunks_mut::<2>().0) {
            self.input[self.cursor] = *sample;
            out[0] = self.output[self.cursor * 2];
            out[1] = self.output[self.cursor * 2 + 1];
            self.cursor += 1;
            if self.cursor == self.frame_size {
                self.cursor = 0;
                self.run_frame();
            }
        }
    }

    /// Like [`process`](Self::process), one sample at a time; returns `(left, right)`.
    pub fn process_sample(&mut self, sample: f32) -> (f32, f32) {
        self.input[self.cursor] = sample;
        let out = (
            self.output[self.cursor * 2],
            self.output[self.cursor * 2 + 1],
        );
        self.cursor += 1;
        if self.cursor == self.frame_size {
            self.cursor = 0;
            self.run_frame();
        }
        out
    }

    /// Clears all internal state — the queued frame and every effect's tail — e.g. when the
    /// sound restarts or seeks.
    pub fn reset(&mut self) {
        self.input.fill(0.0);
        self.output.fill(0.0);
        self.cursor = 0;
        self.last_direct = None;
        self.stale = false;
        self.reset_effects();
    }

    fn reset_effects(&mut self) {
        self.direct_effect.reset();
        self.binaural_effect.reset();
        if let Some(path) = &mut self.reflections {
            path.effect.reset();
            path.decode.reset();
            path.active = false;
        }
    }

    fn run_frame(&mut self) {
        let source = self.view();
        let direct_params = if source.active {
            let terms = source.direct_terms;
            self.outputs
                .direct
                .load()
                .get(&source.entity)
                .cloned()
                .map(|params| DirectTerms::filter(terms, params))
        } else {
            None
        };
        // A source that disappears plays one more frame on its last parameters, ramped to
        // silence, instead of being cut; one that comes back starts from fresh effects and ramps
        // up from silence, instead of replaying whatever the effects held from before.
        let (direct_params, fading_out) = match (direct_params, self.last_direct.take()) {
            (Some(params), _) => {
                if self.stale {
                    self.reset_effects();
                    self.direct_gain = 0.0;
                    self.reflections_gain = 0.0;
                    self.stale = false;
                }
                self.last_direct = Some(params.clone());
                (params, false)
            }
            (None, Some(last)) => (last, true),
            (None, None) => {
                self.output.fill(0.0);
                return;
            }
        };
        if fading_out {
            self.stale = true;
        }

        let Ok(dry) = AudioBufferRef::try_from(self.input.as_slice()) else {
            self.output.fill(0.0);
            return;
        };

        // Direct path: attenuation, filtering and occlusion, then the HRTF.
        let mut direct_ok = false;
        if let Ok(mut mono) = AudioBufferMut::try_from(self.direct_mono.as_mut_slice())
            && self
                .direct_effect
                .apply(&direct_params, &dry, &mut mono)
                .is_ok()
            && let (Ok(mono), Ok(mut stereo)) = (
                AudioBufferRef::try_from(self.direct_mono.as_slice()),
                AudioBufferMut::try_new(&mut self.direct_stereo, 2),
            )
        {
            let direction = source.direction;
            let params = BinauralEffectParams {
                direction: Direction::new(direction.x, direction.y, direction.z),
                interpolation: if source.bilinear {
                    HrtfInterpolation::Bilinear
                } else {
                    HrtfInterpolation::Nearest
                },
                spatial_blend: source.spatial_blend.clamp(0.0, 1.0),
                hrtf: self.hrtf.clone(),
                peak_delays: None,
            };
            direct_ok = self
                .binaural_effect
                .apply(&params, &mono, &mut stereo)
                .is_ok();
        }
        if !direct_ok {
            self.direct_stereo.fill(0.0);
        }

        // Gains ramp linearly across the frame so a change never clicks.
        let n = self.frame_size;
        let target_direct = if fading_out { 0.0 } else { source.direct_gain };
        ramp(
            &mut self.direct_stereo[..n],
            self.direct_gain,
            target_direct,
        );
        ramp(
            &mut self.direct_stereo[n..],
            self.direct_gain,
            target_direct,
        );
        self.direct_gain = target_direct;

        // Reflections: the source's impulse response, decoded against the listener's orientation.
        let target_reflections = if fading_out {
            0.0
        } else {
            source.reflections_gain
        };
        let mut reflected = false;
        if let Some(path) = &mut self.reflections
            && let Some(outputs) = &self.outputs.reflections
        {
            let wanted = source.reflections;
            let snapshot = outputs.load();
            let params = if wanted {
                snapshot.0.get(&source.entity)
            } else {
                None
            };
            if let Some(params) = params {
                reflected = path.render(params, &dry, &self.hrtf, &self.listener);
            } else if path.active {
                // The source stopped reflecting: let the convolution forget its tail.
                path.effect.reset();
                path.decode.reset();
                path.active = false;
            }
            if reflected {
                ramp(
                    &mut path.stereo[..n],
                    self.reflections_gain,
                    target_reflections,
                );
                ramp(
                    &mut path.stereo[n..],
                    self.reflections_gain,
                    target_reflections,
                );
                for (direct, reflection) in self.direct_stereo.iter_mut().zip(&path.stereo) {
                    *direct += reflection;
                }
            }
        }
        self.reflections_gain = target_reflections;

        // Deinterleaved (L…, R…) into the interleaved read-out buffer.
        let (left, right) = self.direct_stereo.split_at(n);
        for ((out, l), r) in self
            .output
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(left)
            .zip(right)
        {
            out[0] = *l;
            out[1] = *r;
        }
    }
}

impl ReflectionPath {
    fn render(
        &mut self,
        params: &audionimbus::dynamic::ReflectionEffectParams,
        dry: &AudioBufferRef<'_>,
        hrtf: &Hrtf,
        listener: &SharedListener,
    ) -> bool {
        let channels = self.channels;
        let Ok(mut ambisonics) = AudioBufferMut::try_new(&mut self.ambisonics, channels) else {
            return false;
        };
        if self.effect.apply(params, dry, &mut ambisonics).is_err() {
            return false;
        }
        let (Ok(ambisonics), Ok(mut stereo)) = (
            AudioBufferRef::try_new(&self.ambisonics, channels),
            AudioBufferMut::try_new(&mut self.stereo, 2),
        ) else {
            return false;
        };
        let decode = AmbisonicsDecodeEffectParams {
            order: self.order,
            hrtf: hrtf.clone(),
            orientation: listener.coordinate_system(),
        };
        self.active = self.decode.apply(&decode, &ambisonics, &mut stereo).is_ok();
        self.active
    }
}

/// Multiplies `samples` by a gain running linearly from `from` to `to`.
fn ramp(samples: &mut [f32], from: f32, to: f32) {
    if from == to {
        if to != 1.0 {
            samples.iter_mut().for_each(|s| *s *= to);
        }
        return;
    }
    let step = (to - from) / samples.len().max(1) as f32;
    for (i, sample) in samples.iter_mut().enumerate() {
        *sample *= from + step * (i + 1) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::ramp;

    #[test]
    fn ramp_ends_on_target() {
        let mut samples = [1.0; 4];
        ramp(&mut samples, 0.0, 1.0);
        assert_eq!(samples, [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn constant_gain_scales() {
        let mut samples = [2.0; 3];
        ramp(&mut samples, 0.5, 0.5);
        assert_eq!(samples, [1.0; 3]);
    }
}
