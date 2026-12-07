//! Playback through [Firewheel](https://crates.io/crates/firewheel), and with it
//! [bevy_seedling](https://crates.io/crates/bevy_seedling): an audio node that spatialises
//! whatever is routed into it.
//!
//! [`SteamAudioNode`] is a Firewheel [`AudioNode`] with two inputs and two outputs. It downmixes
//! its input to mono and renders it binaurally from the position of a
//! [`SpatialSource`] entity. The node holds that entity as its one parameter,
//! [`SteamAudioNode::source`], so one node can play one sound after another from different
//! sources — which is what a bevy_seedling sampler pool does with its effects.
//!
//! # With bevy_seedling
//!
//! Register the node and tell the plugin that a seedling effect belongs to the sample player it
//! is an effect of; then put a `SteamAudioNode` into a player's effects, next to a
//! `SpatialSource` on the player itself:
//!
//! ```ignore
//! use bevy::prelude::*;
//! use bevy_audionimbus::prelude::*;
//! use bevy_seedling::prelude::*;
//!
//! App::new()
//!     .add_plugins((DefaultPlugins, SeedlingPlugins, SteamAudioPlugin::default()))
//!     .register_node::<SteamAudioNode>()
//!     .steam_audio_sources_through::<EffectOf>()
//!     .add_systems(Startup, |mut commands: Commands, assets: Res<AssetServer>| {
//!         commands.spawn((
//!             SamplePlayer::new(assets.load("engine.ogg")).looping(),
//!             SpatialSource::default(),
//!             Transform::from_xyz(4.0, 0.0, -2.0),
//!             sample_effects![SteamAudioNode::default()],
//!         ));
//!     });
//! ```
//!
//! Steam Audio replaces seedling's own spatialisers for such a player: leave out
//! `SpatialBasicNode` and `HrtfNode`, or the sound is panned twice. A player without a
//! `SpatialSource` plays silent through the node.
//!
//! # Finding the source
//!
//! A node whose [`source`](SteamAudioNode::source) is `None` is bound automatically, in
//! [`SteamAudioSystems::Playback`]: to its own entity if that has a
//! [`SpatialSource`], else to its parent ([`ChildOf`]) if that has one, else to the target of any
//! relationship registered with [`SteamAudioNodeAppExt::steam_audio_sources_through`] — seedling's
//! `EffectOf` above. Set `source` yourself to bind it to any other entity.
//!
//! Binding happens once: a bound node keeps its source when it is reparented or the source
//! loses its `SpatialSource` (it then plays silent). Set `source` back to `None` to bind it
//! again. In seedling's flows this does not come up, since effects are despawned with their
//! player.
//!
//! # Sampling rate
//!
//! The stream has to run at
//! [`SteamAudioSettings::sampling_rate`](crate::SteamAudioSettings::sampling_rate): the HRTF and
//! the convolution are built for one rate. On a mismatch the node passes the audio through
//! unchanged, and logs an error when it is built. Firewheel, and seedling by default, run at the output device's rate,
//! which is often 48 kHz (the plugin's default) but may be 44.1 kHz; pick one and set both.
//!
//! # Setup
//!
//! Every node needs the plugin's [`ProcessorFactory`], which travels in its
//! [`SteamAudioNodeConfig`]. The plugin fills that in when a `SteamAudioNode` is added, so it has
//! to be added before the first node is spawned. A node without a factory passes the audio
//! through unchanged.

use bevy::ecs::relationship::Relationship;
use bevy::prelude::*;
use firewheel_core::StreamInfo;
use firewheel_core::channel_config::{ChannelConfig, ChannelCount};
use firewheel_core::diff::{Diff, EventQueue, Patch, PatchError, PathBuilder};
use firewheel_core::event::{ParamData, ProcEvents};
use firewheel_core::node::{
    AudioNode, AudioNodeInfo, AudioNodeProcessor, ConstructProcessorContext, NodeError,
    ProcBuffers, ProcExtra, ProcInfo, ProcStreamCtx, ProcessStatus,
};

use crate::SteamAudioSystems;
use crate::engine::{ProcessorFactory, SteamAudio};
use crate::processor::SpatialProcessor;
use crate::source::SpatialSource;

/// A Firewheel node that spatialises its input from a [`SpatialSource`]; see the
/// [module docs](self).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SteamAudioNode {
    /// The entity whose [`SpatialSource`] the node renders. `None` binds it automatically, see
    /// [Finding the source](self#finding-the-source).
    pub source: Option<Entity>,
}

impl SteamAudioNode {
    /// A node bound to `source`.
    pub fn new(source: Entity) -> Self {
        Self {
            source: Some(source),
        }
    }
}

impl Diff for SteamAudioNode {
    fn diff<E: EventQueue>(&self, baseline: &Self, path: PathBuilder, event_queue: &mut E) {
        if self.source != baseline.source {
            event_queue.push_param(self.source.map(Entity::to_bits), path);
        }
    }
}

impl Patch for SteamAudioNode {
    /// The new [`source`](SteamAudioNode::source).
    type Patch = Option<Entity>;

    fn patch(data: &ParamData, _path: &[u32]) -> Result<Self::Patch, PatchError> {
        match data {
            ParamData::U64(bits) => Entity::try_from_bits(*bits)
                .map(Some)
                .ok_or(PatchError::InvalidData),
            ParamData::None => Ok(None),
            _ => Err(PatchError::InvalidData),
        }
    }

    fn apply(&mut self, patch: Self::Patch) {
        self.source = patch;
    }
}

/// What a [`SteamAudioNode`] is built with. Filled in by the plugin; see
/// [Setup](self#setup).
#[derive(Component, Clone, Default)]
pub struct SteamAudioNodeConfig {
    /// The factory the node's processor is built from.
    pub factory: Option<ProcessorFactory>,
}

impl PartialEq for SteamAudioNodeConfig {
    fn eq(&self, other: &Self) -> bool {
        match (&self.factory, &other.factory) {
            (Some(a), Some(b)) => a.same_engine(b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl std::fmt::Debug for SteamAudioNodeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamAudioNodeConfig")
            .field("factory", &self.factory.is_some())
            .finish()
    }
}

impl AudioNode for SteamAudioNode {
    type Configuration = SteamAudioNodeConfig;

    fn info(&self, _configuration: &Self::Configuration) -> Result<AudioNodeInfo, NodeError> {
        Ok(AudioNodeInfo::new()
            .debug_name("steam audio")
            .channel_config(ChannelConfig {
                num_inputs: ChannelCount::STEREO,
                num_outputs: ChannelCount::STEREO,
            }))
    }

    fn construct_processor(
        &self,
        configuration: &Self::Configuration,
        cx: ConstructProcessorContext,
    ) -> Result<impl AudioNodeProcessor, NodeError> {
        let stream_rate = cx.stream_info.sample_rate.get();
        let block = cx.stream_info.max_block_frames.get() as usize;
        let processor = match &configuration.factory {
            None => {
                error!(
                    "a SteamAudioNode was built without Steam Audio (is SteamAudioPlugin added, \
                     and set up?); it plays unspatialised"
                );
                None
            }
            Some(factory) => match factory.processor_for_entity(self.source) {
                Ok(processor) => Some(processor),
                Err(error) => {
                    error!("Steam Audio processor for a SteamAudioNode: {error}");
                    None
                }
            },
        };
        let expected_rate = processor
            .as_ref()
            .map_or(0, SpatialProcessor::sampling_rate);
        let bypass = processor.is_some() && stream_rate != expected_rate;
        if bypass {
            error!(
                "Firewheel streams at {stream_rate} Hz but Steam Audio was set up for \
                 {expected_rate} Hz; SteamAudioNode plays unspatialised"
            );
        }
        // `tail_len` covers the frame in flight and the reverb; the margin covers an HRIR longer
        // than a small frame. Processing a little silence too long costs next to nothing.
        let silent_limit = processor
            .as_ref()
            .map_or(0, |processor| processor.tail_len() + SILENCE_MARGIN);
        Ok(SteamAudioProcessor {
            processor,
            expected_rate,
            bypass,
            mono: vec![0.0; block.max(1)],
            stereo: vec![0.0; block.max(1) * 2],
            silent_for: usize::MAX,
            silent_limit,
        })
    }
}

/// Silent samples processed beyond [`SpatialProcessor::tail_len`] before the node stops.
const SILENCE_MARGIN: usize = 4096;

/// The audio-thread half of a [`SteamAudioNode`].
struct SteamAudioProcessor {
    processor: Option<SpatialProcessor>,
    expected_rate: u32,
    /// Set while the stream runs at another rate than the processor.
    bypass: bool,
    mono: Vec<f32>,
    stereo: Vec<f32>,
    /// Samples of silent input in a row, saturating; the node stops processing once its tail
    /// has rung out.
    silent_for: usize,
    silent_limit: usize,
}

impl AudioNodeProcessor for SteamAudioProcessor {
    fn events(&mut self, _info: &ProcInfo, events: &mut ProcEvents, _extra: &mut ProcExtra) {
        for source in events.drain_patches::<SteamAudioNode>() {
            if let Some(processor) = &mut self.processor {
                processor.set_source(source);
            }
        }
    }

    fn bypassed(&mut self, bypassed: bool) {
        if bypassed && let Some(processor) = &mut self.processor {
            processor.reset();
            self.silent_for = usize::MAX;
        }
    }

    fn process(
        &mut self,
        info: &ProcInfo,
        ProcBuffers { inputs, outputs }: ProcBuffers,
        _extra: &mut ProcExtra,
    ) -> ProcessStatus {
        let Some(processor) = &mut self.processor else {
            return ProcessStatus::Bypass;
        };
        if self.bypass {
            return ProcessStatus::Bypass;
        }
        let frames = info.frames;
        if info.in_silence_mask.all_channels_silent(inputs.len()) {
            if self.silent_for >= self.silent_limit {
                return ProcessStatus::ClearAllOutputs;
            }
            self.silent_for = self.silent_for.saturating_add(frames);
        } else {
            self.silent_for = 0;
        }

        let [left_out, right_out, ..] = outputs else {
            return ProcessStatus::ClearAllOutputs;
        };
        // Firewheel never hands out more than `max_block_frames`; chunk anyway so a larger
        // block cannot make the audio thread allocate.
        let chunk = self.mono.len();
        let mut start = 0;
        while start < frames {
            let n = chunk.min(frames - start);
            let mono = &mut self.mono[..n];
            match inputs {
                [left, right, ..] => {
                    for ((mono, l), r) in mono
                        .iter_mut()
                        .zip(&left[start..start + n])
                        .zip(&right[start..start + n])
                    {
                        *mono = 0.5 * (l + r);
                    }
                }
                [only] => mono.copy_from_slice(&only[start..start + n]),
                [] => mono.fill(0.0),
            }
            let stereo = &mut self.stereo[..n * 2];
            processor.process(mono, stereo);
            for ((l, r), out) in left_out[start..start + n]
                .iter_mut()
                .zip(&mut right_out[start..start + n])
                .zip(stereo.as_chunks::<2>().0)
            {
                *l = out[0];
                *r = out[1];
            }
            start += n;
        }
        ProcessStatus::OutputsModified
    }

    fn new_stream(&mut self, stream_info: &StreamInfo, _context: &mut ProcStreamCtx) {
        if let Some(processor) = &mut self.processor {
            // The buffers were sized for the old stream; a larger block is chunked.
            self.bypass = stream_info.sample_rate.get() != self.expected_rate;
            processor.reset();
            self.silent_for = usize::MAX;
        }
    }
}

/// Registering relationships a [`SteamAudioNode`] finds its source through.
pub trait SteamAudioNodeAppExt {
    /// Binds every unbound [`SteamAudioNode`] whose entity has an `R` to `R`'s target, if that
    /// has a [`SpatialSource`]. For bevy_seedling's sample effects this is `EffectOf`.
    fn steam_audio_sources_through<R: Relationship>(&mut self) -> &mut Self;
}

impl SteamAudioNodeAppExt for App {
    fn steam_audio_sources_through<R: Relationship>(&mut self) -> &mut Self {
        self.add_systems(
            PostUpdate,
            bind_through::<R>
                .in_set(SteamAudioSystems::Playback)
                .after(bind_through::<ChildOf>),
        )
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(fill_config).add_systems(
        PostUpdate,
        (bind_to_self, bind_through::<ChildOf>.after(bind_to_self))
            .in_set(SteamAudioSystems::Playback),
    );
}

/// Hands every new node the plugin's factory.
fn fill_config(add: On<Add<SteamAudioNode>>, engine: Res<SteamAudio>, mut commands: Commands) {
    commands.entity(add.entity).insert(SteamAudioNodeConfig {
        factory: Some(engine.processor_factory()),
    });
}

fn bind_to_self(mut nodes: Query<(Entity, &mut SteamAudioNode), With<SpatialSource>>) {
    for (entity, mut node) in &mut nodes {
        if node.source.is_none() {
            node.source = Some(entity);
        }
    }
}

fn bind_through<R: Relationship>(
    mut nodes: Query<(&mut SteamAudioNode, &R), Without<SpatialSource>>,
    sources: Query<(), With<SpatialSource>>,
) {
    for (mut node, relationship) in &mut nodes {
        let target = relationship.get();
        if node.source.is_none() && sources.contains(target) {
            node.source = Some(target);
        }
    }
}
