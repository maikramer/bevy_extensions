//! Playback through Bevy's own audio (`bevy_audio`, rodio).
//!
//! Put a [`SpatialAudioPlayer`] on an entity instead of an `AudioPlayer`:
//!
//! ```no_run
//! # use bevy::prelude::*;
//! # use bevy_audionimbus::prelude::*;
//! fn spawn(mut commands: Commands, assets: Res<AssetServer>) {
//!     commands.spawn((
//!         SpatialAudioPlayer(assets.load("engine.ogg")),
//!         PlaybackSettings::LOOP,
//!         SpatialSource::default(),
//!         Transform::from_xyz(4.0, 0.0, -2.0),
//!     ));
//! }
//! ```
//!
//! Once the clip has loaded, the plugin decodes it — once per clip, shared by every player of
//! it — downmixes it to mono (the average of its channels) and resamples it to
//! [`SteamAudioSettings::sampling_rate`](crate::SteamAudioSettings::sampling_rate). Then it
//! inserts an `AudioPlayer<SpatializedAudio>`, which Bevy plays and controls like any other
//! (`AudioSink`: volume, pause, seek, stop). Decoding happens on the main thread, in the frame the
//! clip is first played; the audio thread only reads samples.
//!
//! [`PlaybackSettings`] apply as usual, except:
//! - `spatial` is forced off: Steam Audio is the spatialiser;
//! - `PlaybackMode::Loop`, `start_position` and `duration` are carried out by the decoder itself
//!   (a loop repeats the `start_position` … `start_position + duration` section), because Bevy's
//!   loop replays a buffered first pass and would freeze the spatialisation;
//! - a sound that ends plays on until its processing tail (one frame, plus the reverb's impulse
//!   response with reflections on) has rung out.
//!
//! Changing the `SpatialAudioPlayer` of a playing entity restarts it with the new clip. A player
//! starts one frame after its clip has loaded.

use std::collections::HashMap;
use std::io::Cursor;
use std::num::NonZero;
use std::sync::{Arc, Weak};
use std::time::Duration;

use bevy::audio::{AddAudioSource, AudioPlugin, AudioSink, Decodable, PlaybackMode};
use bevy::prelude::*;
use rodio::source::{SeekError, UniformSourceIterator};

use crate::SteamAudioSystems;
use crate::engine::SteamAudio;
use crate::processor::SpatialProcessor;
use crate::source::{SpatialSource, SpatialSourceHandle};

/// Plays a clip spatialised by Steam Audio. See the [module docs](self).
#[derive(Component, Clone, Debug)]
#[require(SpatialSource, PlaybackSettings)]
pub struct SpatialAudioPlayer(pub Handle<AudioSource>);

/// The `PlaybackSettings` a player was started with, before the plugin rewrote them for Bevy.
#[derive(Component, Clone, Copy)]
struct RequestedPlayback(PlaybackSettings);

/// A clip bound to one source's processor; what an `AudioPlayer` plays.
#[derive(Asset, TypePath)]
pub struct SpatializedAudio {
    clip: Arc<[f32]>,
    /// The section played, in samples.
    start: usize,
    end: usize,
    looping: bool,
    factory: crate::ProcessorFactory,
    source: SpatialSourceHandle,
}

impl Decodable for SpatializedAudio {
    type Decoder = SpatializedDecoder;

    fn decoder(&self) -> Self::Decoder {
        let processor = match self.factory.processor(&self.source) {
            Ok(processor) => Some(processor),
            Err(error) => {
                error!(
                    "Steam Audio processor for {}: {error}",
                    self.source.entity()
                );
                None
            }
        };
        let tail = processor.as_ref().map_or(0, SpatialProcessor::tail_len);
        SpatializedDecoder {
            clip: self.clip.clone(),
            start: self.start,
            end: self.end,
            position: self.start,
            looping: self.looping,
            processor,
            sample_rate: NonZero::new(self.factory.sampling_rate()).unwrap_or(NonZero::<u32>::MIN),
            right: None,
            tail,
            tail_len: tail,
        }
    }
}

/// The rodio source of a [`SpatializedAudio`]: interleaved binaural stereo.
pub struct SpatializedDecoder {
    clip: Arc<[f32]>,
    start: usize,
    end: usize,
    position: usize,
    looping: bool,
    processor: Option<SpatialProcessor>,
    sample_rate: NonZero<u32>,
    /// The right sample of the pair whose left one was returned last.
    right: Option<f32>,
    /// Silent input samples still to feed after the clip ended, to let the effects ring out.
    tail: usize,
    tail_len: usize,
}

impl SpatializedDecoder {
    fn next_input(&mut self) -> Option<f32> {
        if self.position >= self.end && self.looping && self.end > self.start {
            self.position = self.start;
        }
        if self.position < self.end {
            let sample = self.clip[self.position];
            self.position += 1;
            return Some(sample);
        }
        if self.tail > 0 {
            self.tail -= 1;
            return Some(0.0);
        }
        None
    }
}

impl Iterator for SpatializedDecoder {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(right) = self.right.take() {
            return Some(right);
        }
        let sample = self.next_input()?;
        let processor = self.processor.as_mut()?;
        let (left, right) = processor.process_sample(sample);
        self.right = Some(right);
        Some(left)
    }
}

impl rodio::Source for SpatializedDecoder {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).expect("2 is not zero")
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        (!self.looping).then(|| {
            let samples = self.end - self.start + self.tail_len;
            Duration::from_secs_f64(samples as f64 / f64::from(self.sample_rate.get()))
        })
    }

    /// Jumps to `pos` within the played section (wrapping on a loop) and clears the effects.
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let len = self.end - self.start;
        let mut offset = (pos.as_secs_f64() * f64::from(self.sample_rate.get())) as usize;
        if self.looping && len > 0 {
            offset %= len;
        }
        self.position = self.start + offset.min(len);
        self.tail = self.tail_len;
        self.right = None;
        if let Some(processor) = &mut self.processor {
            processor.reset();
        }
        Ok(())
    }
}

/// Averages the channels of each frame into one.
struct Downmix<S> {
    inner: S,
}

impl<S: rodio::Source> Iterator for Downmix<S> {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let channels = self.inner.channels().get();
        let mut sum = self.inner.next()?;
        for _ in 1..channels {
            sum += self.inner.next().unwrap_or(0.0);
        }
        Some(sum / f32::from(channels))
    }
}

impl<S: rodio::Source> rodio::Source for Downmix<S> {
    fn current_span_len(&self) -> Option<usize> {
        let channels = usize::from(self.inner.channels().get());
        self.inner.current_span_len().map(|len| len / channels)
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::<u16>::MIN
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// The whole clip as mono samples at `sample_rate`.
fn decode(audio: &AudioSource, sample_rate: NonZero<u32>) -> Option<Arc<[f32]>> {
    let decoder = rodio::Decoder::builder()
        .with_byte_len(audio.bytes.len() as u64)
        .with_data(Cursor::new(audio.clone()))
        .build();
    match decoder {
        Ok(decoder) => Some(
            UniformSourceIterator::new(
                Downmix { inner: decoder },
                NonZero::<u16>::MIN,
                sample_rate,
            )
            .collect(),
        ),
        Err(error) => {
            error!("decoding a SpatialAudioPlayer clip: {error}");
            None
        }
    }
}

/// Decoded clips, shared by every player of the same clip while any of them plays it.
#[derive(Resource, Default)]
struct DecodedClips(HashMap<AssetId<AudioSource>, Weak<[f32]>>);

pub(crate) fn build(app: &mut App) {
    if !app.is_plugin_added::<AudioPlugin>() {
        warn!(
            "SteamAudioPlugin was added without (or before) Bevy's AudioPlugin; \
             SpatialAudioPlayer will not play"
        );
        return;
    }
    app.add_audio_source::<SpatializedAudio>()
        .init_resource::<DecodedClips>()
        .add_systems(
            PostUpdate,
            (forget_changed_clips, restart_changed_players, start_players)
                .chain()
                .in_set(SteamAudioSystems::Playback),
        );
}

/// Drops the decoded copy of a clip whose asset changed (a hot reload), so it is decoded anew.
fn forget_changed_clips(
    mut events: MessageReader<AssetEvent<AudioSource>>,
    mut decoded: ResMut<DecodedClips>,
) {
    for event in events.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
            decoded.0.remove(id);
        }
    }
    decoded.0.retain(|_, clip| clip.strong_count() > 0);
}

/// Stops a playing entity whose `SpatialAudioPlayer` changed, so it starts again with the new clip.
fn restart_changed_players(
    players: Query<
        Entity,
        (
            Changed<SpatialAudioPlayer>,
            With<AudioPlayer<SpatializedAudio>>,
        ),
    >,
    mut commands: Commands,
) {
    for entity in &players {
        commands
            .entity(entity)
            .remove::<(AudioPlayer<SpatializedAudio>, AudioSink)>();
    }
}

/// Turns loaded [`SpatialAudioPlayer`]s into `AudioPlayer`s.
#[allow(clippy::type_complexity)]
fn start_players(
    engine: Res<SteamAudio>,
    clips: Res<Assets<AudioSource>>,
    mut decoded: ResMut<DecodedClips>,
    mut spatialized: ResMut<Assets<SpatializedAudio>>,
    players: Query<
        (
            Entity,
            &SpatialAudioPlayer,
            &SpatialSourceHandle,
            &PlaybackSettings,
            Option<&RequestedPlayback>,
        ),
        Without<AudioPlayer<SpatializedAudio>>,
    >,
    mut commands: Commands,
) {
    let sample_rate = NonZero::new(engine.settings().sampling_rate).unwrap_or(NonZero::<u32>::MIN);
    for (entity, player, source, settings, requested) in &players {
        let Some(audio) = clips.get(&player.0) else {
            continue;
        };
        let id = player.0.id();
        let clip = match decoded.0.get(&id).and_then(Weak::upgrade) {
            Some(clip) => clip,
            None => {
                let Some(clip) = decode(audio, sample_rate) else {
                    continue;
                };
                decoded.0.insert(id, Arc::downgrade(&clip));
                clip
            }
        };

        let requested = requested.map_or(*settings, |requested| requested.0);
        let rate = f64::from(sample_rate.get());
        let start = requested
            .start_position
            .map_or(0, |start| (start.as_secs_f64() * rate) as usize)
            .min(clip.len());
        let end = requested
            .duration
            .map_or(clip.len(), |duration| {
                start.saturating_add((duration.as_secs_f64() * rate) as usize)
            })
            .min(clip.len());

        let mut playback = requested;
        playback.spatial = false;
        playback.start_position = None;
        playback.duration = None;
        let looping = matches!(requested.mode, PlaybackMode::Loop);
        if looping {
            playback.mode = PlaybackMode::Once;
        }
        let handle = spatialized.add(SpatializedAudio {
            clip,
            start,
            end,
            looping,
            factory: engine.processor_factory(),
            source: source.clone(),
        });
        commands.entity(entity).insert((
            AudioPlayer(handle),
            playback,
            RequestedPlayback(requested),
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rodio::Source as _;

    use super::*;
    use crate::SteamAudioSettings;
    use crate::shared::SourceState;

    const RATE: u32 = 48_000;
    const FRAME: usize = 256;

    /// `frames` frames of 16-bit PCM, every channel of a frame set to `values`.
    fn wav(frames: u32, values: &[i16]) -> AudioSource {
        let channels = values.len() as u16;
        let data_len = frames * u32::from(channels) * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * u32::from(channels) * 2).to_le_bytes());
        bytes.extend_from_slice(&(channels * 2).to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for _ in 0..frames {
            for value in values {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        AudioSource {
            bytes: bytes.into(),
        }
    }

    fn rate() -> NonZero<u32> {
        NonZero::new(RATE).unwrap()
    }

    fn player(samples: usize, looping: bool) -> SpatializedAudio {
        let engine = SteamAudio::new(&SteamAudioSettings {
            frame_size: FRAME as u32,
            ..SteamAudioSettings::default()
        })
        .expect("Steam Audio");
        let clip = decode(&wav(samples as u32, &[0]), rate()).expect("decodes");
        SpatializedAudio {
            end: clip.len(),
            clip,
            start: 0,
            looping,
            factory: engine.processor_factory(),
            source: SpatialSourceHandle(Arc::new(SourceState::new(Entity::PLACEHOLDER))),
        }
    }

    #[test]
    fn a_clip_plays_once_in_stereo_plus_its_tail() {
        let decoder = player(1000, false).decoder();
        assert_eq!(decoder.channels().get(), 2);
        assert_eq!(decoder.sample_rate().get(), RATE);
        let expected = 1000 + 2 * FRAME;
        assert_eq!(
            decoder.total_duration(),
            Some(Duration::from_secs_f64(expected as f64 / f64::from(RATE)))
        );
        assert_eq!(decoder.count(), 2 * expected);
    }

    #[test]
    fn a_looping_clip_does_not_end() {
        let decoder = player(1000, true).decoder();
        assert_eq!(decoder.total_duration(), None);
        assert_eq!(decoder.take(2 * 10_000).count(), 2 * 10_000);
    }

    #[test]
    fn stereo_is_averaged_not_truncated() {
        let clip = decode(&wav(100, &[16_000, -8_000]), rate()).expect("decodes");
        assert_eq!(clip.len(), 100);
        let expected = (16_000.0 - 8_000.0) / 2.0 / 32_768.0;
        assert!(
            clip.iter().all(|s| (s - expected).abs() < 1e-3),
            "{}",
            clip[0]
        );
    }

    #[test]
    fn a_section_plays_and_seeking_restarts_the_tail() {
        let mut audio = player(4_800, false);
        audio.start = 1_000;
        audio.end = 2_000;
        let mut decoder = audio.decoder();
        assert_eq!(decoder.by_ref().count(), 2 * (1_000 + 2 * FRAME));
        decoder.try_seek(Duration::from_millis(10)).expect("seeks");
        // 10 ms is 480 samples into the 1000-sample section.
        assert_eq!(decoder.count(), 2 * (520 + 2 * FRAME));
    }
}
