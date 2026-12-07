//! End-to-end tests against the real Steam Audio library.
//!
//! They need `libphonon` at link and run time; `cargo test --features auto-install` fetches it.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_audionimbus::prelude::*;

const RATE: u32 = 48_000;
const FRAME: u32 = 256;

fn app(settings: SteamAudioSettings) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .add_plugins(SteamAudioPlugin::new(settings));
    app
}

fn settings() -> SteamAudioSettings {
    SteamAudioSettings {
        sampling_rate: RATE,
        frame_size: FRAME,
        ..default()
    }
}

/// A square wall of `half` metres half-width facing the listener at depth `z`, both windings so
/// either side blocks.
fn wall(z: f32, half: f32) -> AcousticMesh {
    let positions = vec![
        Vec3::new(-half, -half, z),
        Vec3::new(half, -half, z),
        Vec3::new(half, half, z),
        Vec3::new(-half, half, z),
    ];
    let indices = vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2];
    AcousticMesh::from_triangles(positions, indices, AcousticMaterial::CONCRETE)
}

fn processor(app: &App, entity: Entity) -> SpatialProcessor {
    let handle = app
        .world()
        .get::<SpatialSourceHandle>(entity)
        .expect("handle inserted");
    app.world()
        .resource::<SteamAudio>()
        .processor(handle)
        .expect("processor")
}

/// A 500 Hz sine, one frame of it.
fn sine(phase: &mut f32) -> Vec<f32> {
    (0..FRAME)
        .map(|_| {
            *phase += std::f32::consts::TAU * 500.0 / RATE as f32;
            0.5 * phase.sin()
        })
        .collect()
}

/// Mean square of the left and right channel of `frames` frames.
fn energy(processor: &mut SpatialProcessor, frames: usize) -> (f32, f32) {
    let mut phase = 0.0;
    let mut out = vec![0.0; FRAME as usize * 2];
    let (mut left, mut right) = (0.0, 0.0);
    for _ in 0..frames {
        processor.process(&sine(&mut phase), &mut out);
        for pair in out.as_chunks::<2>().0 {
            left += pair[0] * pair[0];
            right += pair[1] * pair[1];
        }
    }
    let n = (frames * FRAME as usize) as f32;
    (left / n, right / n)
}

/// Runs the app until `done` holds, at most a few seconds of wall-clock time.
fn run_until(app: &mut App, mut done: impl FnMut(&mut App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        app.update();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the simulation did not settle in time");
}

#[test]
fn occlusion_direction_and_removal() {
    let mut app = app(settings());
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    app.world_mut()
        .spawn((wall(-5.0, 3.0), Transform::default()));
    let source = SpatialSource {
        transmission: false,
        ..default()
    };
    // Same distance, one behind the wall straight ahead, one in the open to the right.
    let hidden = app
        .world_mut()
        .spawn((source.clone(), Transform::from_xyz(0.0, 0.0, -10.0)))
        .id();
    let open = app
        .world_mut()
        .spawn((source, Transform::from_xyz(10.0, 0.0, 0.0)))
        .id();
    app.update();

    let mut hidden_processor = processor(&app, hidden);
    let mut open_processor = processor(&app, open);

    // Wait until the direct simulation has seen the open source *and* the committed wall.
    let mut hidden_energy = (0.0, 0.0);
    let mut open_energy = (0.0, 0.0);
    run_until(&mut app, |_| {
        open_energy = energy(&mut open_processor, 8);
        hidden_energy = energy(&mut hidden_processor, 8);
        let open_total = open_energy.0 + open_energy.1;
        open_total > 0.0 && (hidden_energy.0 + hidden_energy.1) < 0.05 * open_total
    });

    assert!(
        open_energy.1 > 2.0 * open_energy.0,
        "a source to the right is louder in the right ear: {open_energy:?}"
    );

    // Removing the component silences its processors.
    app.world_mut().entity_mut(open).remove::<SpatialSource>();
    app.update();
    energy(&mut open_processor, 2);
    let after = energy(&mut open_processor, 4);
    assert_eq!(after, (0.0, 0.0), "a removed source is silent");
}

#[test]
fn unsimulated_source_is_silent() {
    // No listener: nothing is published, so nothing may be heard.
    let mut app = app(settings());
    let entity = app
        .world_mut()
        .spawn((SpatialSource::default(), Transform::from_xyz(1.0, 0.0, 0.0)))
        .id();
    app.update();
    let mut processor = processor(&app, entity);
    assert_eq!(energy(&mut processor, 4), (0.0, 0.0));
}

#[test]
fn reflections_ring_on_after_the_sound_stops() {
    let mut app = app(SteamAudioSettings {
        reflections: Some(ReflectionsSettings {
            num_rays: 2048,
            num_bounces: 8,
            duration: 1.0,
            ..default()
        }),
        ..settings()
    });
    // A closed concrete box, 8 × 4 × 8 m: six walls, wound both ways.
    let (x, y, z) = (4.0, 2.0, 4.0);
    let corners = [
        Vec3::new(-x, -y, -z),
        Vec3::new(x, -y, -z),
        Vec3::new(x, y, -z),
        Vec3::new(-x, y, -z),
        Vec3::new(-x, -y, z),
        Vec3::new(x, -y, z),
        Vec3::new(x, y, z),
        Vec3::new(-x, y, z),
    ];
    let faces = [
        [0, 1, 2, 3],
        [5, 4, 7, 6],
        [4, 0, 3, 7],
        [1, 5, 6, 2],
        [3, 2, 6, 7],
        [4, 5, 1, 0],
    ];
    let mut indices = Vec::new();
    for [a, b, c, d] in faces {
        indices.extend([a, b, c, a, c, d, a, c, b, a, d, c]);
    }
    app.world_mut().spawn((
        AcousticMesh::from_triangles(corners.to_vec(), indices, AcousticMaterial::CONCRETE),
        Transform::default(),
    ));
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    let source = app
        .world_mut()
        .spawn((
            SpatialSource::default().with_reflections(),
            Transform::from_xyz(2.0, 0.0, -2.0),
        ))
        .id();
    let dry = app
        .world_mut()
        .spawn((
            SpatialSource::default(),
            Transform::from_xyz(2.0, 0.0, -2.0),
        ))
        .id();
    app.update();
    let mut wet = processor(&app, source);
    let mut control = processor(&app, dry);

    let mut tail = 0.0;
    run_until(&mut app, |_| {
        tail = tail_energy(&mut wet);
        tail > 1e-6
    });
    let control_tail = tail_energy(&mut control);
    assert!(
        control_tail < 1e-9 && tail > 1e3 * control_tail,
        "only the reflecting source rings on: {tail} vs {control_tail}"
    );
}

/// Plays a burst, then silence, and measures what is heard well after the direct sound passed.
fn tail_energy(processor: &mut SpatialProcessor) -> f32 {
    let silence = vec![0.0; FRAME as usize];
    let mut out = vec![0.0; FRAME as usize * 2];
    processor.reset();
    let mut phase = 0.0;
    for _ in 0..4 {
        processor.process(&sine(&mut phase), &mut out);
    }
    // Three frames of silence flush the direct path out of the one-frame delay and the HRTF.
    for _ in 0..3 {
        processor.process(&silence, &mut out);
    }
    let mut tail = 0.0;
    for _ in 0..8 {
        processor.process(&silence, &mut out);
        tail += out.iter().map(|s| s * s).sum::<f32>();
    }
    tail
}

/// CPU time this process has used, from /proc/self/stat (utime + stime).
#[cfg(target_os = "linux")]
fn cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("procfs");
    // Fields after the parenthesised command name; utime and stime are fields 14 and 15.
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    // USER_HZ is 100 on every Linux the tests run on.
    Duration::from_millis(ticks * 10)
}

#[test]
#[cfg(target_os = "linux")]
fn simulation_threads_sleep_between_frames() {
    let mut app = app(SteamAudioSettings {
        reflections: Some(ReflectionsSettings::default()),
        ..settings()
    });
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    app.world_mut()
        .spawn((wall(-5.0, 3.0), Transform::default()));
    for x in 0..4 {
        app.world_mut().spawn((
            SpatialSource::default().with_reflections(),
            Transform::from_xyz(x as f32, 0.0, -8.0),
        ));
    }
    for _ in 0..5 {
        app.update();
    }
    // Let the last frame's passes finish, then measure a second with no new frame.
    std::thread::sleep(Duration::from_millis(500));
    let before = cpu_time();
    std::thread::sleep(Duration::from_secs(1));
    let used = cpu_time() - before;
    assert!(
        used < Duration::from_millis(100),
        "the simulation keeps a core busy without new frames: {used:?} CPU in 1 s"
    );
}

#[test]
fn a_mesh_without_cpu_data_is_skipped_not_a_panic() {
    let mut app = app(settings());
    let mesh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Mesh::from(Cuboid::new(2.0, 2.0, 2.0)));
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(mesh.clone()),
            AcousticMesh::new(AcousticMaterial::BRICK),
            Transform::default(),
        ))
        .id();
    app.update();
    assert_eq!(app.world().resource::<SteamAudio>().mesh_count(), 1);

    // What extraction to the render world does to a RENDER_WORLD-only mesh.
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .get_mut(&mesh)
        .unwrap()
        .take_gpu_data()
        .expect("takes the data");
    // Force a rebuild.
    app.world_mut()
        .get_mut::<Transform>(entity)
        .unwrap()
        .translation
        .x = 1.0;
    app.update();
    app.update();
}
