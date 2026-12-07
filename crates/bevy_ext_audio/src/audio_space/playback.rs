//! Route one instance through Steam Audio before the channel's existing fader.
use super::{DistanceAttenuation, SpatialSource, SteamAudio};
use bevy::{ecs::system::SystemParam, prelude::*};
use bevy_audionimbus::kira::SpatialEffectBuilder;
use bevy_kira_audio::prelude::{
    AudioEffect, AudioInstance, AudioTween, Effect, Frame, Info, PlayAudioCommand, PlaybackState,
};
use kira::effect::EffectBuilder;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

// Kira owns the track through loading, pauses and the convolution tail.
// Its lifetime also covers failed plays and cancellation before playback.
struct SpatialTrack(SpatialEffectBuilder, Arc<()>);
struct TrackEffect {
    inner: Box<dyn Effect>,
    _life: Arc<()>,
}

impl AudioEffect for SpatialTrack {
    type Handle = ();
    fn build_effect(self) -> (Box<dyn Effect>, ()) {
        (
            Box::new(TrackEffect {
                inner: self.0.build().0,
                _life: self.1,
            }),
            (),
        )
    }
}

impl Effect for TrackEffect {
    fn init(&mut self, rate: u32, buffer: usize) {
        self.inner.init(rate, buffer);
    }
    fn on_change_sample_rate(&mut self, rate: u32) {
        self.inner.on_change_sample_rate(rate);
    }
    fn on_start_processing(&mut self) {
        self.inner.on_start_processing();
    }
    fn process(&mut self, input: &mut [Frame], dt: f64, info: &Info) {
        self.inner.process(input, dt, info);
    }
}

#[derive(Component)]
pub(super) struct SourceLifetime {
    track: Weak<()>,
    instance: Handle<AudioInstance>,
    finished_at: Option<Instant>,
}

#[derive(Resource, Default)]
pub(super) struct RemovedSources(Vec<(Weak<()>, Handle<AudioInstance>)>);

// Scene changes can remove a source while Kira is still loading its clip.
// Keep the stop request until the instance exists or its track is released.
pub(super) fn source_removed(
    event: On<Remove<SourceLifetime>>,
    sources: Query<&SourceLifetime>,
    mut removed: ResMut<RemovedSources>,
) {
    if let Ok(source) = sources.get(event.entity)
        && source.track.strong_count() != 0
    {
        removed
            .0
            .push((source.track.clone(), source.instance.clone()));
    }
}

pub(super) fn stop_removed(
    mut removed: ResMut<RemovedSources>,
    instances: Option<ResMut<Assets<AudioInstance>>>,
) {
    let Some(mut instances) = instances else {
        return;
    };
    removed.0.retain(|(track, handle)| {
        if let Some(mut sound) = instances.get_mut(handle) {
            sound.stop(AudioTween::linear(std::time::Duration::from_millis(40)));
            false
        } else {
            track.strong_count() != 0
        }
    });
}

pub(super) fn retire_sources(
    mut commands: Commands,
    engine: Option<Res<SteamAudio>>,
    mut instances: Option<ResMut<Assets<AudioInstance>>>,
    mut sources: Query<(Entity, &mut SourceLifetime)>,
) {
    let Some(engine) = engine else { return };
    let settings = engine.settings();
    let frame_secs = settings.frame_size as f32 / settings.sampling_rate as f32;
    let tail = Duration::from_secs_f32(
        settings.reflections.as_ref().map_or(0.0, |r| r.duration) + 2.0 * frame_secs,
    );
    let now = Instant::now();
    for (entity, mut lifetime) in &mut sources {
        let sound = instances
            .as_deref_mut()
            .and_then(|a| a.get_mut(&lifetime.instance));
        let released = lifetime.track.strong_count() == 0;
        if let Some(mut sound) = sound {
            match sound.state() {
                // Kira can retain the last discarded DSP object until another
                // sub-track is allocated. The IR duration bounds its audible tail.
                PlaybackState::Stopped => {
                    lifetime.finished_at.get_or_insert(now);
                }
                PlaybackState::Paused { .. } | PlaybackState::Pausing { .. } if released => {
                    // Kira played dry after reaching its sub-track capacity.
                    sound.resume(AudioTween::linear(Duration::ZERO));
                }
                _ => {}
            }
        }
        if released
            || lifetime
                .finished_at
                .is_some_and(|t| now.duration_since(t) >= tail)
        {
            commands.entity(entity).despawn();
        }
    }
}

#[derive(Component)]
pub(super) struct WaitingForSimulation(Handle<AudioInstance>);

// A short attack (particularly the cart's tine) can finish before the first
// simulation pass when the world is loading. Start the clip at that pass.
pub(super) fn start_ready(
    mut commands: Commands,
    engine: Res<SteamAudio>,
    instances: Option<ResMut<Assets<AudioInstance>>>,
    waiting: Query<(Entity, &WaitingForSimulation)>,
) {
    let Some(mut instances) = instances else {
        return;
    };
    for (entity, waiting) in &waiting {
        if let Some(mut sound) = instances.get_mut(&waiting.0)
            && engine.direct_params(entity).is_some()
            && matches!(
                sound.state(),
                PlaybackState::Paused { .. } | PlaybackState::Pausing { .. }
            )
        {
            sound.resume(AudioTween::linear(std::time::Duration::ZERO));
            commands.entity(entity).remove::<WaitingForSimulation>();
        }
    }
}

#[derive(SystemParam)]
pub struct SpatialPlayback<'w, 's> {
    commands: Commands<'w, 's>,
    engine: Option<Res<'w, SteamAudio>>,
}

impl SpatialPlayback<'_, '_> {
    pub fn point(&mut self, play: &mut PlayAudioCommand, pos: Vec3) -> Option<Entity> {
        self.attach(
            play,
            Transform::from_translation(pos),
            SpatialSource {
                distance_attenuation: DistanceAttenuation::InverseDistance { min_distance: 5.0 },
                reflections: true,
                ..default()
            },
        )
    }

    /// Adds the effect to an ordinary Kira play command, including a loop.
    /// A missing engine leaves the command available for stereo playback.
    pub fn attach(
        &mut self,
        play: &mut PlayAudioCommand,
        pose: Transform,
        source: SpatialSource,
    ) -> Option<Entity> {
        let engine = self.engine.as_deref()?;
        let entity = self.commands.spawn_empty().id();
        match engine
            .processor_factory()
            .processor_for_entity(Some(entity))
        {
            Ok(processor) => {
                let token = Arc::new(());
                let instance = play.paused().handle();
                self.commands.entity(entity).insert((
                    pose,
                    source,
                    WaitingForSimulation(instance.clone()),
                    SourceLifetime {
                        track: Arc::downgrade(&token),
                        instance,
                        finished_at: None,
                    },
                ));
                play.with_effect(SpatialTrack(SpatialEffectBuilder::new(processor), token));
                Some(entity)
            }
            Err(error) => {
                warn_once!("Steam Audio processor: {error}");
                self.commands.entity(entity).despawn();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_space::{AcousticMaterial, AcousticMesh, SpatialListener};
    use bevy_audionimbus::{SteamAudioPlugin, SteamAudioSettings};
    use kira::info::MockInfoBuilder;
    use std::time::{Duration, Instant};

    // Exercises the effect that a Kira play command actually receives. No
    // device is needed: the test reads the two channels at the track output.
    #[test]
    fn wall_filters_the_kira_track_and_its_tail_owns_the_source() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            SteamAudioPlugin::new(SteamAudioSettings::default()),
        ))
        .add_systems(PreUpdate, retire_sources);
        app.world_mut().spawn(SpatialListener);
        let token = Arc::new(());
        let emitter = app
            .world_mut()
            .spawn((
                SpatialSource::default(),
                Transform::from_xyz(3., 0., 0.),
                SourceLifetime {
                    track: Arc::downgrade(&token),
                    instance: Handle::default(),
                    finished_at: None,
                },
            ))
            .id();
        let processor = app
            .world()
            .resource::<SteamAudio>()
            .processor_factory()
            .processor_for_entity(Some(emitter))
            .unwrap();
        let (mut track, ()) =
            SpatialTrack(SpatialEffectBuilder::new(processor), token).build_effect();
        track.init(48_000, 512);
        let info = MockInfoBuilder::new().build();
        let mut level = |app: &mut App, accept: &dyn Fn(f32, f32) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                app.update();
                let mut frames = std::array::from_fn::<_, 512, _>(|i| {
                    Frame::from_mono((std::f32::consts::TAU * i as f32 / 32.).sin() * 0.2)
                });
                track.process(&mut frames, 1. / 48_000., &info);
                let (l, r) = frames.iter().fold((0., 0.), |(l, r), f| {
                    (l + f.left * f.left, r + f.right * f.right)
                });
                if accept(l, r) {
                    break l + r;
                }
                assert!(
                    Instant::now() < deadline,
                    "simulation did not converge: L={l} R={r}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let open = level(&mut app, &|l, r| r > 0.01 && r > l * 1.5);
        app.world_mut().spawn(AcousticMesh::from_triangles(
            vec![
                Vec3::new(1., -3., -3.),
                Vec3::new(1., -3., 3.),
                Vec3::new(1., 3., 3.),
                Vec3::new(1., 3., -3.),
            ],
            vec![0, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0],
            AcousticMaterial::BRICK,
        ));
        level(&mut app, &|l, r| l + r < open * 0.2);
        assert!(app.world().get::<SpatialSource>(emitter).is_some());
        drop(track);
        app.update();
        assert!(app.world().get_entity(emitter).is_err());
    }
}
