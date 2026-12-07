//! Positional audio on the existing Kira mixer.

pub use bevy_audionimbus::prelude::{
    AcousticMaterial, AcousticMesh, Directivity, DistanceAttenuation, Occlusion, SpatialListener,
    SpatialSource, SteamAudio, SteamAudioSystems,
};
mod playback;
use bevy::prelude::*;
pub use playback::SpatialPlayback;

/// Optional acoustic material on an authored collider or its rigid body.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct AcousticSurface(pub AcousticMaterial);

/// Source profile on the owner of a positional script loop. Its forward
/// axis (-Z) supplies the orientation for a directional emitter.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct EmitterProfile(pub SpatialSource);

/// Raios de oclusão por frame (rodam pelos emitters activos).
pub const OCCLUSION_RAYS: usize = 8;
/// Ganho quando o raio acerta geometria antes da fonte.
pub const OCCLUDED_GAIN: f32 = 0.35;

#[derive(Component, Reflect)]
#[reflect(Component)]
#[type_path = "viber::audio_space"]
pub struct SpatialOneShot {
    pub pos: Vec3,
    /// Ganho extra da oclusão, 1 = livre.
    pub occlusion: f32,
}

/// Ganho final: distância linear até `radius` vezes a oclusão.
pub fn spatial_gain(distance: f32, radius: f32, occlusion: f32) -> f32 {
    let atten = (1.0 - distance / radius.max(1.0)).clamp(0.0, 1.0);
    atten * occlusion.clamp(0.0, 1.0)
}

/// `hit` é a distância ao primeiro volume. Se for menor que a fonte, está ocluído.
pub fn occlusion_of(hit: Option<f32>, source_distance: f32) -> f32 {
    match hit {
        Some(toi) if toi + 0.3 < source_distance => OCCLUDED_GAIN,
        _ => 1.0,
    }
}

/// Índice do próximo emitter a testar (roda, não testa todos no mesmo frame).
pub fn next_ray_cursor(cursor: usize, len: usize, budget: usize) -> (usize, usize) {
    if len == 0 || budget == 0 {
        return (cursor, 0);
    }
    let n = budget.min(len);
    ((cursor + n) % len, n)
}

pub struct AudioSpacePlugin;

impl Plugin for AudioSpacePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(bevy_kira_audio::SpatialAudioPlugin);
        app.insert_resource(bevy_kira_audio::DefaultSpatialRadius { radius: 40.0 });
        app.add_systems(
            PostUpdate,
            ensure_listener.before(SteamAudioSystems::Publish),
        );
        if std::env::var("VAEL_STEAM_AUDIO").as_deref() == Ok("0") {
            return;
        }
        // Kira uses CPAL's default output configuration. Match the actual mixer
        // (not the rate of an OGG) when constructing the HRTF and convolvers.
        use cpal::traits::{DeviceTrait, HostTrait};
        let Some(config) = cpal::default_host()
            .default_output_device()
            .and_then(|device| device.default_output_config().ok())
        else {
            return;
        };
        use bevy_audionimbus::{ReflectionsSettings, SteamAudioPlugin, SteamAudioSettings};
        app.add_plugins(SteamAudioPlugin::new(SteamAudioSettings {
            sampling_rate: config.sample_rate(),
            reflections: Some(ReflectionsSettings {
                num_rays: 512,
                num_bounces: 4,
                max_sources: 8,
                duration: 0.8,
                ..default()
            }),
            ..default()
        }));
        app.init_resource::<playback::RemovedSources>()
            .add_observer(playback::source_removed)
            .add_systems(
                PreUpdate,
                (playback::retire_sources, playback::stop_removed),
            )
            .add_systems(
                PostUpdate,
                playback::start_ready
                    .in_set(SteamAudioSystems::Playback)
                    .run_if(resource_exists::<SteamAudio>),
            );
    }
}

fn ensure_listener(
    mut commands: Commands,
    engine: Option<Res<SteamAudio>>,
    cameras: Query<
        (
            Entity,
            Option<&Camera>,
            Option<&bevy::camera::RenderTarget>,
            Has<crate::AudioEar>,
        ),
        With<Camera3d>,
    >,
    receivers: Query<Entity, With<bevy_kira_audio::SpatialAudioReceiver>>,
    listeners: Query<Entity, With<SpatialListener>>,
) {
    let active = cameras
        .iter()
        .filter(|(_, cam, target, _)| bevy_ext_core::camera::is_window_camera(*cam, *target))
        .max_by_key(|(e, _, _, preferred)| (*preferred, std::cmp::Reverse(*e)))
        .map(|(e, ..)| e);
    for entity in &receivers {
        if Some(entity) != active {
            commands
                .entity(entity)
                .remove::<bevy_kira_audio::SpatialAudioReceiver>();
        }
    }
    for entity in &listeners {
        if Some(entity) != active {
            commands.entity(entity).remove::<SpatialListener>();
        }
    }
    if let Some(entity) = active {
        if !receivers.contains(entity) {
            commands
                .entity(entity)
                .insert(bevy_kira_audio::SpatialAudioReceiver);
        }
        if engine.is_some() && !listeners.contains(entity) {
            commands.entity(entity).insert(SpatialListener);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_wall_between_ear_and_source_ducks_the_gain() {
        let open = spatial_gain(10.0, 40.0, occlusion_of(None, 10.0));
        let blocked = spatial_gain(10.0, 40.0, occlusion_of(Some(2.0), 10.0));
        assert!(blocked < open);
        assert!(occlusion_of(Some(9.9), 10.0) > 0.9);
    }

    #[test]
    fn the_ray_budget_rotates_instead_of_restarting() {
        let (cursor, n) = next_ray_cursor(0, 20, OCCLUSION_RAYS);
        assert_eq!(n, OCCLUSION_RAYS);
        assert_eq!(cursor, OCCLUSION_RAYS);
        let (cursor, _) = next_ray_cursor(16, 20, OCCLUSION_RAYS);
        assert_eq!(cursor, 4);
    }

    /// Everything Steam Audio logs while a capturing context is the current one.
    static STEAM_LOG: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn reflection_warnings() -> Vec<String> {
        STEAM_LOG
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.contains("Simulating reflections"))
            .cloned()
            .collect()
    }

    /// Steam Audio keeps one logger per process and the last context created owns it: a context
    /// with a callback takes it over, the plugin's simulator included.
    fn capture_steam_log() -> bevy_audionimbus::audionimbus::Context {
        use bevy_audionimbus::audionimbus::{Context, ContextSettings, log_callback};
        Context::try_new(&ContextSettings::new().with_log_callback(log_callback!(
            |_level, message| STEAM_LOG.lock().unwrap().push(message.to_owned())
        )))
        .expect("context")
    }

    /// Runs one reflections pass by hand, two sources switched on against room for one — what
    /// Steam Audio warns about — and keeps the capturing context once the warning was seen. Other
    /// tests in this binary create contexts of their own, so the callback can be replaced.
    fn warn_by_hand() -> bevy_audionimbus::audionimbus::Context {
        use bevy_audionimbus::audionimbus::dynamic::{
            ReflectionsSettings as SteamReflectionsSettings, Scene, SimulationInputs,
            SimulationParameters, SimulationSettings, SimulationSharedInputs, Simulator, Source,
        };
        use bevy_audionimbus::audionimbus::{
            AudioSettings, ConvolutionParameters, ConvolutionSettings, CoordinateSystem,
            DirectSimulationSettings, Point, RayTracerSettings, ReflectionsSharedInputs,
            SimulationFlags,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let context = capture_steam_log();
            let mut simulator = Simulator::try_new(
                &context,
                &SimulationSettings::new(&AudioSettings {
                    sampling_rate: 48_000,
                    frame_size: 256,
                })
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
                })),
            )
            .expect("simulator");
            let scene = Scene::try_new(&context, RayTracerSettings::Default).expect("scene");
            simulator.try_set_scene(&scene).expect("scene set");
            simulator.commit();
            for _ in 0..2 {
                let source = Source::try_new(
                    &simulator,
                    SimulationFlags::DIRECT | SimulationFlags::REFLECTIONS,
                )
                .expect("source");
                simulator.try_add_source(&source).expect("source added");
                source
                    .set_inputs_subset(
                        SimulationFlags::REFLECTIONS,
                        &SimulationInputs {
                            source: CoordinateSystem {
                                right: Point::new(1.0, 0.0, 0.0),
                                up: Point::new(0.0, 1.0, 0.0),
                                ahead: Point::new(0.0, 0.0, -1.0),
                                origin: Point::new(1.0, 0.0, 0.0),
                            },
                            parameters: SimulationParameters {
                                reflections: Some(ConvolutionParameters::default().into()),
                                ..Default::default()
                            },
                        },
                    )
                    .expect("inputs");
            }
            simulator.commit();
            simulator
                .set_shared_inputs(
                    SimulationFlags::REFLECTIONS,
                    &SimulationSharedInputs::new(CoordinateSystem {
                        right: Point::new(1.0, 0.0, 0.0),
                        up: Point::new(0.0, 1.0, 0.0),
                        ahead: Point::new(0.0, 0.0, -1.0),
                        origin: Point::new(0.0, 0.0, 0.0),
                    })
                    .with_reflections(ReflectionsSharedInputs {
                        num_rays: 16,
                        num_bounces: 1,
                        duration: 0.1,
                        order: 1,
                        irradiance_min_distance: 1.0,
                    }),
                )
                .expect("shared inputs");
            simulator.run_reflections().expect("reflections pass");
            if !reflection_warnings().is_empty() {
                return context;
            }
            assert!(
                Instant::now() < deadline,
                "Steam Audio's warning was never logged: {:?}",
                *STEAM_LOG.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `max_sources` only holds if a source that leaves the budget is taken out of the reflections
    /// pass. The crate never switched it off, and Steam Audio kept counting it against the
    /// maximum: a warning on every pass, and the newest sources dropped instead of the farthest
    /// (`../vendor/bevy_audionimbus/VAEL_PATCH.md`).
    #[test]
    fn a_source_that_leaves_the_reflection_budget_is_switched_off() {
        use bevy_audionimbus::{ReflectionsSettings, SteamAudioPlugin, SteamAudioSettings};
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            SteamAudioPlugin::new(SteamAudioSettings {
                reflections: Some(ReflectionsSettings {
                    num_rays: 16,
                    num_bounces: 1,
                    duration: 0.1,
                    ambisonics_order: 1,
                    max_sources: 1,
                    num_threads: 1,
                    num_diffuse_samples: 4,
                    irradiance_min_distance: 1.0,
                }),
                ..default()
            }),
        ));
        app.world_mut().spawn(SpatialListener);
        let source = SpatialSource::default().with_reflections();
        let near = app
            .world_mut()
            .spawn((source.clone(), Transform::from_xyz(1.0, 0.0, 0.0)))
            .id();
        let far = app
            .world_mut()
            .spawn((source, Transform::from_xyz(5.0, 0.0, 0.0)))
            .id();
        // The plugin's own context came last; from here the capturing one is the current logger.
        let _logger = warn_by_hand();
        let settle = |app: &mut App| {
            for _ in 0..30 {
                app.update();
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        settle(&mut app);
        STEAM_LOG.lock().unwrap().clear();
        // The far source comes nearer than the near one and takes the only place.
        app.world_mut()
            .get_mut::<Transform>(far)
            .unwrap()
            .translation
            .x = 0.5;
        app.world_mut()
            .get_mut::<Transform>(near)
            .unwrap()
            .translation
            .x = 6.0;
        settle(&mut app);

        let warnings = reflection_warnings();
        assert!(
            warnings.is_empty(),
            "the source that left the budget stayed in the reflections pass: {warnings:?}"
        );
    }
}
