//! A tone circling the listener, passing behind a concrete wall once a lap.
//!
//! Put on headphones:
//!
//! ```sh
//! cargo run --example orbit --features auto-install
//! ```
//!
//! The tone moves round your head (HRTF) and is muffled while the wall is between you and it —
//! with a little of it still coming through the concrete (transmission).

use std::f32::consts::TAU;
use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::audio::AudioPlugin;
use bevy::prelude::*;
use bevy_audionimbus::prelude::*;

const RADIUS: f32 = 4.0;
const LAP_SECONDS: f32 = 8.0;

#[derive(Component)]
struct Orbit;

fn main() {
    App::new()
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
                1.0 / 60.0,
            ))),
            bevy::log::LogPlugin::default(),
            TransformPlugin,
            AssetPlugin::default(),
            AudioPlugin::default(),
        ))
        .init_asset::<Mesh>()
        // After AudioPlugin, so SpatialAudioPlayer can register with it.
        .add_plugins(SteamAudioPlugin::default())
        .add_systems(Startup, setup)
        .add_systems(Update, orbit)
        .run();
}

fn setup(mut commands: Commands, mut clips: ResMut<Assets<AudioSource>>) {
    commands.spawn((SpatialListener, Transform::default()));

    // A 6 × 4 m concrete wall 2 m in front of the listener, facing it.
    let (w, h, z) = (3.0, 2.0, -2.0);
    commands.spawn((
        AcousticMesh::from_triangles(
            vec![
                Vec3::new(-w, -h, z),
                Vec3::new(w, -h, z),
                Vec3::new(w, h, z),
                Vec3::new(-w, h, z),
            ],
            // Both windings, so the wall blocks from either side.
            vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
            AcousticMaterial::CONCRETE,
        ),
        Transform::default(),
    ));

    commands.spawn((
        Orbit,
        SpatialAudioPlayer(clips.add(tone())),
        PlaybackSettings::LOOP,
        SpatialSource {
            occlusion: Occlusion::Volumetric {
                radius: 0.5,
                samples: 16,
            },
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, -RADIUS),
    ));
}

fn orbit(time: Res<Time>, mut sources: Query<&mut Transform, With<Orbit>>) {
    let angle = time.elapsed_secs() / LAP_SECONDS * TAU;
    for mut transform in &mut sources {
        transform.translation = Vec3::new(angle.sin() * RADIUS, 0.0, -angle.cos() * RADIUS);
    }
}

/// One second of a pulsing 440 Hz tone as a 16-bit mono WAV file.
fn tone() -> AudioSource {
    const RATE: u32 = 48_000;
    let samples: Vec<i16> = (0..RATE)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let envelope = (t * TAU * 2.0).sin().max(0.0);
            (0.4 * envelope * (t * TAU * 440.0).sin() * f32::from(i16::MAX)) as i16
        })
        .collect();
    let data_len = samples.len() as u32 * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    AudioSource {
        bytes: bytes.into(),
    }
}
