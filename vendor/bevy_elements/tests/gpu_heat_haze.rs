//! Heat haze on a real GPU (issue #50, `docs/research/heat-haze.md`, Validation targets 1–3): a
//! frame with no live emitter is the frame with no haze; one emitter warps the scene in its
//! plume's screen region and nowhere else; and the same scene is written twice, haze off and haze on, to
//! `/tmp/fleet/haze-off.png` and `/tmp/fleet/haze-on.png` for the owner's judgement.
//!
//! Needs a GPU: `cargo test --release --test gpu_heat_haze -- --ignored --test-threads=1`. It
//! shares the process with nothing else and holds the crate's GPU lock as every GPU test does.

mod support;

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use bevy::app::AppExit;
use bevy::camera::{PerspectiveProjection, Projection};
use bevy::prelude::*;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::time::TimeUpdateStrategy;
use bevy_elements::*;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

const DT: f64 = 1.0 / 60.0;
const SIZE: u32 = 512;

#[derive(Resource)]
struct Target(Handle<Image>);

/// The scene's fires: how many flames stand in the row, and the emitters a host publishes for
/// them — `None` publishes nothing, `Some([..])` one strength per flame (0 is switched off).
#[derive(Resource, Clone, Copy)]
struct Fire {
    flames: usize,
    strengths: Option<&'static [f32]>,
}

/// The fires stand on this row, 2.5 m ahead of the eye, feet 0.6 m below it: the haze of each
/// crosses the posts' middle and the frame's centre.
const FIRE_ROW: Vec3 = Vec3::new(0.0, 0.4, -2.5);
/// The spacing of the row, m: one radius and a half between feet, so two fires' hazes overlap
/// a little and the wall between them still shows.
const FIRE_SPACING: f32 = 0.55;
/// The fires' radius, m.
const FIRE_RADIUS: f32 = 0.35;

fn fire_position(i: usize) -> Vec3 {
    FIRE_ROW + Vec3::X * ((i as f32 - 0.5) * FIRE_SPACING)
}

/// A fixed scene: a lit wall of posts 4 m behind a fire, seen from 3 m, the camera still.
///
/// The posts are emissive boxes with a fixed radiance and no sun, so the frame is the same from
/// run to run and only the haze can move a pixel.
fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    fire: Res<Fire>,
) {
    let mut target = Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba16Float, None);
    target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = images.add(target);
    commands.insert_resource(Target(image.clone()));
    commands.spawn((
        Camera3d::default(),
        bevy::camera::RenderTarget::Image(image.into()),
        Projection::Perspective(PerspectiveProjection {
            fov: 60f32.to_radians(),
            ..default()
        }),
        ElementsCamera::default(),
        Transform::from_xyz(0.0, 1.0, 0.0),
    ));
    // A wall of posts 4 m ahead, on a plane 2.4 m wide, each 6 cm across: fine detail the haze
    // can visibly bend.
    let post = meshes.add(Cuboid::new(0.06, 2.4, 0.06));
    let lit = materials.add(StandardMaterial {
        base_color: Color::srgb(0.10, 0.09, 0.08),
        unlit: true,
        ..default()
    });
    for i in 0..16 {
        let x = -1.2 + i as f32 * 0.16;
        commands.spawn((
            Mesh3d(post.clone()),
            MeshMaterial3d(lit.clone()),
            Transform::from_xyz(x, 1.0, -4.0),
        ));
    }
    if fire.flames > 0 {
        // The fires themselves: bright cones on the row, so the capture reads as fires and the
        // shimmer is judged against the things that make it. `unlit` draws base colour and
        // nothing else: a fire is its own light.
        let flame = materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.55, 0.12),
            unlit: true,
            ..default()
        });
        let cone = meshes.add(Cone {
            radius: FIRE_RADIUS,
            height: 2.5 * FIRE_RADIUS,
        });
        for i in 0..fire.flames {
            commands.spawn((
                Mesh3d(cone.clone()),
                MeshMaterial3d(flame.clone()),
                Transform::from_translation(fire_position(i) + Vec3::Y * (1.25 * FIRE_RADIUS)),
            ));
        }
    }
    if let Some(strengths) = fire.strengths {
        let mut haze = HeatHaze::default();
        haze.set(
            strengths
                .iter()
                .enumerate()
                .map(|(i, s)| HeatEmitter::new(fire_position(i), FIRE_RADIUS, *s)),
        );
        commands.insert_resource(haze);
    }
}

fn build(fire: Fire) -> App {
    let mut app = App::new();
    app.add_plugins((support::headless_plugins(), ElementsPlugins))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            DT,
        )))
        .insert_resource(WorldClock {
            paused: true,
            ..WorldClock::new(CivilDate::new(2026, 6, 21)).at_hour(12.0)
        })
        .insert_resource(fire)
        .add_systems(Startup, setup);
    support::finish(&mut app);
    app
}

/// The linear radiance of every pixel after `frames` updates.
fn frame(app: &mut App, frames: usize) -> Vec<[f32; 3]> {
    for _ in 0..frames {
        app.update();
    }
    let image = app.world().resource::<Target>().0.clone();
    let bytes = support::read_texture(app, image, SIZE as usize * 8, SIZE as usize);
    (0..(SIZE * SIZE) as usize)
        .map(|k| {
            let h = |o: usize| {
                support::half(u16::from_le_bytes([bytes[k * 8 + o], bytes[k * 8 + o + 1]]))
            };
            [h(0), h(2), h(4)]
        })
        .collect()
}

/// Write a frame as an 8-bit PNG (gamma 2.2, alpha opaque) at `path`, making the directory.
fn write_png(pixels: &[[f32; 3]], path: &str) {
    if let Some(dir) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
    }
    let file = std::fs::File::create(path).unwrap_or_else(|e| panic!("create {path}: {e}"));
    let mut encoder = png::Encoder::new(file, SIZE, SIZE);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("PNG header");
    let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for p in pixels {
        for c in p.iter().take(3) {
            data.push((c.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
        }
        data.push(255);
    }
    writer.write_image_data(&data).expect("PNG data");
}

/// Where two frames differ: the mean absolute difference over the frame, the largest one and
/// where it is, and the number of pixels over `over` (a linear radiance, 0–1).
struct Change {
    mean: f64,
    peak: f64,
    at: (usize, usize),
    over: usize,
}

fn diff(a: &[[f32; 3]], b: &[[f32; 3]], over: f32) -> Change {
    let (mut sum, mut peak, mut at, mut counted) = (0.0, 0.0, (0, 0), 0);
    for (k, (p, q)) in a.iter().zip(b).enumerate() {
        let d = (0..3).map(|c| (p[c] - q[c]).abs() as f64).sum::<f64>() / 3.0;
        sum += d;
        if d > peak {
            peak = d;
            at = (k % SIZE as usize, k / SIZE as usize);
        }
        if d > over as f64 {
            counted += 1;
        }
    }
    Change {
        mean: sum / (SIZE * SIZE) as f64,
        peak,
        at,
        over: counted,
    }
}

/// Whether a pixel is the fire's own: `srgb(1, 0.55, 0.12)` drawn unlit is an orange whose red
/// leads its green by more than twice and its blue by more than four. The posts are neutral
/// grey, the sky blue and the ground a pale grey-blue, so none of them passes.
fn is_flame(p: &[f32; 3]) -> bool {
    p[0] > 0.12 && p[0] > 2.0 * p[1] && p[1] > 1.8 * p[2]
}

/// The flame-coloured pixels of a frame.
fn flame_pixels(frame: &[[f32; 3]]) -> usize {
    frame.iter().filter(|p| is_flame(p)).count()
}

/// The fire's screen column and its flame's top row, from its flame-coloured pixels.
fn flame_extent(frame: &[[f32; 3]]) -> (f64, usize) {
    let (mut sum, mut n, mut top) = (0.0f64, 0.0f64, SIZE as usize);
    for (k, p) in frame.iter().enumerate() {
        if is_flame(p) {
            sum += (k % SIZE as usize) as f64;
            n += 1.0;
            top = top.min(k / SIZE as usize);
        }
    }
    (sum / n.max(1.0), top)
}

/// The luminance of a pixel at `(x, y)` in a frame, `0` off the frame.
fn luminance_at(frame: &[[f32; 3]], x: i64, y: usize) -> f64 {
    if x < 0 || x >= SIZE as i64 {
        return 0.0;
    }
    let p = frame[y * SIZE as usize + x as usize];
    0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64
}

/// The centroid of the horizontal gradient over `x0 ± half` on row `y`: a post edge's subpixel
/// position, to a few hundredths of a pixel.
fn edge_centroid(frame: &[[f32; 3]], y: usize, x0: i64, half: i64) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for x in (x0 - half).max(1)..=(x0 + half).min(SIZE as i64 - 1) {
        let g = (luminance_at(frame, x, y) - luminance_at(frame, x - 1, y)).abs();
        sum += g * x as f64;
        n += g;
    }
    sum / n.max(1e-9)
}

/// Every post edge on row `y`, as `(x, shift in px)`: a peak of the quiet frame's gradient, its
/// centroid in each frame, and the difference (`+` toward larger x).
fn edge_shifts(quiet: &[[f32; 3]], hazy: &[[f32; 3]], y: usize) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut x = 2i64;
    while x < SIZE as i64 - 2 {
        let g = (luminance_at(quiet, x + 1, y) - luminance_at(quiet, x - 1, y)).abs();
        let left = (luminance_at(quiet, x - 1, y) - luminance_at(quiet, x - 3, y)).abs();
        let right = (luminance_at(quiet, x + 3, y) - luminance_at(quiet, x + 1, y)).abs();
        // A local gradient peak with some contrast: a post's edge, not the sky's noise.
        if g > 0.05 && g >= left && g >= right {
            let before = edge_centroid(quiet, y, x, 4);
            let after = edge_centroid(hazy, y, x, 4);
            if after.is_finite() && before.is_finite() {
                out.push((before, after - before));
            }
            x += 6;
            continue;
        }
        x += 1;
    }
    out
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_no_emitters_draws_nothing() {
    let _lock = serial();
    // Validation 1: with no live emitter the pass does not run, the ping-pong pair is not
    // flipped, and the frame is the frame. GPU output here is not bit-deterministic (the crate's
    // own tests say so), so the renderer's own run-to-run spread is measured first — the same
    // scene built twice — and a switched-off emitter must stay inside it.
    let mut none = build(Fire {
        flames: 1,
        strengths: None,
    });
    let plain = frame(&mut none, 8);
    let mut twice = build(Fire {
        flames: 1,
        strengths: None,
    });
    let again = frame(&mut twice, 8);
    let noise = diff(&plain, &again, 1.0e-3);
    println!(
        "the renderer's own run-to-run spread: mean {}, peak {} at {:?}",
        noise.mean, noise.peak, noise.at
    );

    let mut off = build(Fire {
        flames: 1,
        strengths: Some(&[0.0]),
    });
    let switched_off = frame(&mut off, 8);
    let change = diff(&plain, &switched_off, 1.0e-3);
    assert!(
        change.mean <= 4.0 * noise.mean + 1e-6 && change.peak <= 4.0 * noise.peak + 1e-3,
        "an emitter of strength 0 must not move the frame beyond the renderer's own spread: \
         mean {} (noise {}), peak {} (noise {}) at {:?}",
        change.mean,
        noise.mean,
        change.peak,
        noise.peak,
        change.at
    );
    // Finding 7: a fire that goes out clears the reported count in the frame it goes out, so a
    // host reading the stats is never told about a plume that is no longer there.
    let mut dying = build(Fire {
        flames: 1,
        strengths: Some(&[1.0]),
    });
    let _ = frame(&mut dying, 8);
    assert_eq!(
        dying.world().resource::<HeatHazeStats>().emitters,
        1,
        "the burning fire reaches the pass"
    );
    dying.world_mut().resource_mut::<HeatHaze>().clear();
    let _ = frame(&mut dying, 4);
    let stats = dying.world().resource::<HeatHazeStats>().clone();
    assert_eq!(stats.emitters, 0, "the count follows the fire out");
    let frames_drawn = stats.dispatched;
    let _ = frame(&mut dying, 4);
    assert_eq!(
        dying.world().resource::<HeatHazeStats>().dispatched,
        frames_drawn,
        "and the pass stops drawing once the fire is out"
    );

    let stats = off.world().resource::<HeatHazeStats>().clone();
    assert_eq!(
        stats.emitters, 0,
        "no live emitter reaches the pass's buffer"
    );
    assert_eq!(
        stats.dispatched, 0,
        "the pass does not draw with no live emitter"
    );

    for app in [&mut none, &mut twice, &mut off, &mut dying] {
        app.world_mut().write_message(AppExit::Success);
        app.update();
    }
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_emitters_warp_the_scene() {
    let _lock = serial();
    // Validation 2 to 5: with one emitter the frame changes above the flame and nowhere the
    // plume does not reach, the emitter reaches the pass's buffer, the fire keeps its own
    // silhouette, and the background is pushed away from it.
    let mut off = build(Fire {
        flames: 1,
        strengths: Some(&[0.0]),
    });
    let quiet = frame(&mut off, 8);
    // The same scene again, haze off: the pixels that differ are the renderer's own noise, and a
    // pixel that differs there says nothing about the pass (a post's edge is one).
    let mut twin = build(Fire {
        flames: 1,
        strengths: Some(&[0.0]),
    });
    let quiet2 = frame(&mut twin, 8);
    let mut on = build(Fire {
        flames: 1,
        strengths: Some(&[1.0]),
    });
    let hazy = frame(&mut on, 8);
    // And the same burning scene a second time: both ran the pass (and so both flipped the
    // ping-pong pair), so any difference between them is the renderer's, not the pass's.
    let mut onagain = build(Fire {
        flames: 1,
        strengths: Some(&[1.0]),
    });
    let hazy2 = frame(&mut onagain, 8);
    let noisy = |x: usize, y: usize| {
        let k = y * SIZE as usize + x;
        (0..3).any(|c| quiet[k][c] != quiet2[k][c])
    };

    let stats = on.world().resource::<HeatHazeStats>().clone();
    assert_eq!(stats.emitters, 1, "the emitter reaches the pass's buffer");
    assert!(
        stats.dispatched > 0,
        "the pass drew with a live emitter on a followed camera"
    );

    let change = diff(&quiet, &hazy, 1.0e-3);
    println!(
        "haze-on against haze-off: mean {}, peak {} at {:?}, {} pixels over 1e-3",
        change.mean, change.peak, change.at, change.over
    );
    assert!(
        change.peak > 1e-3,
        "a fire 2.5 m away must move the frame: mean {}, peak {} at {:?}",
        change.mean,
        change.peak,
        change.at
    );

    // Finding 4: the fire is never refracted by its own heat. The cone's flame-coloured pixels
    // must keep within 5 % — on the pre-review code the pass ate a quarter of them and its base.
    let (quiet_flame, hazy_flame) = (flame_pixels(&quiet), flame_pixels(&hazy));
    println!("the fire's own pixels: {quiet_flame} off, {hazy_flame} on");
    assert!(
        quiet_flame > 2000,
        "the capture must show the fire to judge it ({quiet_flame} pixels)"
    );
    let kept = hazy_flame as f64 / quiet_flame as f64;
    assert!(
        (0.95..=1.05).contains(&kept),
        "the fire must keep its own silhouette: {hazy_flame} of {quiet_flame} pixels ({:.1} %)",
        (kept - 1.0) * 100.0
    );

    // Finding 5: outside the plume the pass is an identity. The horizon band is where any uv
    // rounding shows (the ground meets the sky in a hard line), so the test measures it far from
    // the flame's column, where the profile is zero — the review's own measure, x < 118 and
    // x > 396 — and requires those pixels not to move at all.
    let fire_column = flame_extent(&quiet).0 as usize;
    let far = |x: usize| x < fire_column.saturating_sub(138) || x > fire_column + 140;
    let mut moved = 0usize;
    for y in 240..276 {
        for x in 0..SIZE as usize {
            if !far(x) || noisy(x, y) {
                continue;
            }
            let k = y * SIZE as usize + x;
            if quiet[k] != hazy[k] {
                moved += 1;
            }
        }
    }
    println!("the horizon band outside the plume: {moved} deterministic pixels moved");
    {
        // The same two frames, both with the pass: if the band is static there, the movement
        // above is the ping-pong flip's own (a downstream pass writing to whichever half is
        // "main" that frame), not the heat haze's sampling.
        let mut both = 0usize;
        let mut peak = 0.0f64;
        for y in 240..276 {
            for x in 0..SIZE as usize {
                let k = y * SIZE as usize + x;
                if hazy[k] != hazy2[k] {
                    both += 1;
                    peak = peak.max(
                        (0..3)
                            .map(|c| (hazy[k][c] - hazy2[k][c]).abs() as f64)
                            .sum::<f64>()
                            / 3.0,
                    );
                }
            }
        }
        println!("  the same burning scene twice: {both} pixels differ, largest {peak:.3e}");
    }
    for y in [254usize, 255, 256, 257, 258] {
        let k = y * SIZE as usize + 20;
        println!("  row {y} x 20: off {:?} on {:?}", quiet[k], hazy[k]);
    }
    for y in 240..276 {
        let xs: Vec<usize> = (0..SIZE as usize)
            .filter(|x| {
                far(*x)
                    && !noisy(*x, y)
                    && quiet[y * SIZE as usize + *x] != hazy[y * SIZE as usize + *x]
            })
            .collect();
        if !xs.is_empty() {
            let peak = xs
                .iter()
                .map(|x| {
                    let k = y * SIZE as usize + x;
                    (0..3)
                        .map(|c| (quiet[k][c] - hazy[k][c]).abs() as f64)
                        .sum::<f64>()
                        / 3.0
                })
                .fold(0.0f64, f64::max);
            println!(
                "row {y}: {} moved, x {}..{}, largest {peak:.3e}",
                xs.len(),
                xs[0],
                xs[xs.len() - 1]
            );
        }
    }
    assert_eq!(
        moved, 0,
        "outside the plume the pass must be an identity, the horizon band included"
    );
    let corner = (SIZE as usize - 1) * SIZE as usize + SIZE as usize - 1;
    if !noisy(corner % SIZE as usize, corner / SIZE as usize) {
        assert_eq!(
            quiet[corner], hazy[corner],
            "the frame's far corner is not in the plume"
        );
    }

    // Finding 3: a hot core is a diverging lens, so the scene above the flame is pushed AWAY from
    // the flame's screen column. Measured per post edge on a row above the flame's tip: each edge
    // is localised to a subpixel centroid in both frames, and the edge's own shift says which way
    // that part of the background moved. A global profile match would average a warp that varies
    // across the row, so the measurement is one edge at a time.
    let (fire_x, tip_y) = flame_extent(&quiet);
    println!("the fire's column is x {fire_x:.1}, its flame's tip row {tip_y}");
    let mut moves: Vec<(f64, f64)> = Vec::new();
    for dy in [6usize, 16] {
        let y = tip_y.saturating_sub(dy);
        for (edge_x, shift) in edge_shifts(&quiet, &hazy, y) {
            println!("row {y}, edge at x {edge_x:.1}: {shift:+.2} px");
            moves.push((edge_x - fire_x, shift));
        }
    }
    // Edges within the plume's reach and outside the flame's own screen column, where a post edge
    // is a clean gradient of dark against bright.
    let left: Vec<f64> = moves
        .iter()
        .filter(|(d, _)| (-100.0..-18.0).contains(d))
        .map(|m| m.1)
        .collect();
    let right: Vec<f64> = moves
        .iter()
        .filter(|(d, _)| (18.0..100.0).contains(d))
        .map(|m| m.1)
        .collect();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    println!(
        "outward motion: {:.2} px on the left ({} edges), {:.2} px on the right ({} edges)",
        mean(&left),
        left.len(),
        mean(&right),
        right.len()
    );
    assert!(
        left.len() >= 2 && right.len() >= 2,
        "the row above the fire must hold post edges on both sides: {} left, {} right",
        left.len(),
        right.len()
    );
    assert!(
        mean(&left) < -0.15 && mean(&right) > 0.15,
        "the scene above the fire must be pushed outward, away from it: {:.2} px left, {:.2} px right",
        mean(&left),
        mean(&right)
    );

    write_png(&quiet, "/tmp/fleet/haze-off.png");
    write_png(&hazy, "/tmp/fleet/haze-on.png");
    for path in ["/tmp/fleet/haze-off.png", "/tmp/fleet/haze-on.png"] {
        let size = std::fs::metadata(path)
            .unwrap_or_else(|e| panic!("{path} was not written: {e}"))
            .len();
        assert!(size > 1024, "{path} is a real image ({size} bytes)");
    }

    for app in [&mut off, &mut twin, &mut on, &mut onagain] {
        app.world_mut().write_message(AppExit::Success);
        app.update();
    }
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_a_dead_emitter_ahead_of_a_live_one_does_not_hide_it() {
    let _lock = serial();
    // Finding 1: the pass reads `count` leading records, so a list whose first emitter is out
    // must compact the live one forward. On the pre-review code the frame was the frame of no
    // haze at all: the live fire sat behind a zeroed record the shader never reached.
    let mut off = build(Fire {
        flames: 2,
        strengths: Some(&[0.0, 0.0]),
    });
    let quiet = frame(&mut off, 8);
    let mut mixed = build(Fire {
        flames: 2,
        strengths: Some(&[0.0, 1.0]),
    });
    let hazy = frame(&mut mixed, 8);
    assert_eq!(
        mixed.world().resource::<HeatHazeStats>().emitters,
        1,
        "the live emitter of a mixed list reaches the pass"
    );
    let change = diff(&quiet, &hazy, 1.0e-3);
    assert!(
        change.peak > 1e-3,
        "the second fire of a mixed list must haze: mean {}, peak {} at {:?}",
        change.mean,
        change.peak,
        change.at
    );
    write_png(&hazy, "/tmp/fleet/haze-mixed.png");
    for app in [&mut off, &mut mixed] {
        app.world_mut().write_message(AppExit::Success);
        app.update();
    }
}
