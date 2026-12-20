//! Heat haze: the shimmer of hot air over a fire, drawn as a screen-space refraction of the
//! scene behind it (issue #50, `docs/research/heat-haze.md`).
//!
//! A game publishes its fires as plain data — [`HeatEmitter`] — in the [`HeatHaze`] resource
//! (at most [`MAX_HEAT_EMITTERS`] of them); [`HeatHazePlugin`] warps the frame over each one in a
//! fullscreen pass after the main pass, through the plume's own transverse index gradient, which
//! rises with the fire's convection and fades with height and with distance. A hot core is a
//! diverging lens, so the scene above a fire is pushed outward from it, and the haze starts at the
//! flame's tip, so the fire keeps its own silhouette.
//!
//! Every pixel no plume reaches is returned unchanged, and with no live emitter the pass does not
//! run at all. It reads the depth prepass, so a fire behind a wall does not haze the wall. It
//! needs `Msaa::Off` (which `ElementsCamera` inserts) and an HDR camera.

mod gpu;
pub use gpu::HeatHazePass;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bevy::asset::embedded_asset;
use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use bevy::render::storage::ShaderBuffer;

use crate::gpu::grid::storage_buffer;
use crate::plugin::{ElementsUnits, ElementsView, ensure_gpu_core, needs_depth_prepass};

/// Most emitters a frame uploads; a host that publishes more keeps the first this many and is
/// warned once. A pixel pays one projection an emitter until the plume's screen box rejects it,
/// and two noise samples only where the plume reaches, so the pass's cost is the plume area the
/// frame covers: 0.32 ms at 1920 × 1080 and 0.20 ms at 3840 × 2160 with eight fires across the
/// frame, measured (`docs/guide/performance.md`). Mirrors `HEAT_EMITTERS` in `haze.wesl`.
pub const MAX_HEAT_EMITTERS: usize = 8;

/// A flame's height in its own radii: a flame is about two and a half times as tall as wide.
/// The haze starts above it, so a fire never refracts its own silhouette away.
const FLAME_HEIGHT_PER_RADIUS: f32 = 2.5;
/// The haze's own height above the flame's tip, in the fire's radii.
const HAZE_HEIGHT_PER_RADIUS: f32 = 2.5;
/// The radius (in the emitter's radii) at which the transverse index gradient peaks: `1/√2` of a
/// Gaussian core `exp(−r²)`.
const PROFILE_PEAK_R: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// The radius by which the gradient has died (`exp(−r²)` is 0.008 at 2.2).
const PROFILE_END_R: f32 = 2.2;
/// Where the profile starts its fade to zero, as a share of [`PROFILE_END_R`].
const PROFILE_FADE_START: f32 = 0.7;
/// The share of the emitter's strength its plume's top keeps (the haze thins with height).
const PLUME_TOP_SHARE: f32 = 0.4;
/// The displacement at the profile's peak, as a share of the plume's screen radius.
const WARP_PER_RADIUS: f32 = 0.2;
/// The largest displacement the pass asks of one pixel, uv: a strong emitter near the camera
/// cannot smear the frame's edge.
const MAX_WARP_UV: f32 = 0.05;
/// The smallest plume the pass draws, uv: about two pixels at a 512-pixel frame, below which a
/// plume is aliased rather than hazed.
const MIN_SCREEN_RADIUS_UV: f32 = 0.004;
/// The turbulence's swing of the profile, ± this share.
const NOISE_SWING: f32 = 0.35;
/// The tangential wobble, as a share of the radial displacement.
const NOISE_TANGENT: f32 = 0.25;
/// The turbulence's rise, plume heights a second.
const RISE_RATE_PER_S: f32 = 1.4;
/// Noise cells across a plume's radius.
const NOISE_CELLS_R: f32 = 5.0;
/// The shader's clock wraps here so f32 keeps its resolution, s (as the precipitation pass's).
const TIME_WRAP_S: f32 = 1024.0;

/// A source of hot air: a fire (or a vent, a hot spring) at `position` in world units, and how
/// wide and how strong its plume is.
///
/// `position` is the fire's foot. Its flame stands two and a half radii above it, and the haze
/// rises from the flame's tip another two and a half radii; nothing below the tip is bent, so a
/// fire is never seen through its own haze. A plume is drawn where its screen image is wide
/// enough to shimmer. A host publishes its fires in [`HeatHaze`]; nothing in this crate spawns
/// one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HeatEmitter {
    /// The base of the plume, world units. A consumer that works in metres takes
    /// [`ElementsUnits::point_to_world`](crate::ElementsUnits::point_to_world).
    pub position: Vec3,
    /// Half the fire's visible width, m. Also its plume's height ÷ 2.5.
    pub radius: f32,
    /// The displacement at the plume's edge, as a share of the plume's screen radius, 0–1. Zero
    /// (or a radius of zero) switches the emitter off.
    pub strength: f32,
}

impl HeatEmitter {
    /// An emitter at `position` (world units) of `radius` (m) and `strength` (0–1).
    pub fn new(position: Vec3, radius: f32, strength: f32) -> Self {
        Self {
            position,
            radius,
            strength,
        }
    }

    /// Whether this emitter is drawn at all.
    fn is_live(&self) -> bool {
        self.strength > 0.0
            && self.radius > 0.0
            && self.strength.is_finite()
            && self.radius.is_finite()
    }
}

/// The fires whose hot air shimmers. Set it each frame from the host's own flames; it holds at
/// most [`MAX_HEAT_EMITTERS`], and publishing more keeps the first and warns once.
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_elements::*;
/// fn publish(flames: Query<&Transform, With<Flame>>, mut haze: ResMut<HeatHaze>) {
///     haze.set(flames.iter().map(|t| HeatEmitter::new(t.translation, 0.4, 1.0)));
/// }
/// # #[derive(Component)] struct Flame;
/// ```
#[derive(Resource, Clone, Debug, Default, PartialEq, Reflect)]
pub struct HeatHaze {
    emitters: Vec<HeatEmitter>,
}

impl HeatHaze {
    /// The emitters being drawn, in the order they were set.
    pub fn emitters(&self) -> &[HeatEmitter] {
        &self.emitters
    }

    /// Replace the emitters with `emitters`, keeping the first [`MAX_HEAT_EMITTERS`].
    pub fn set(&mut self, emitters: impl IntoIterator<Item = HeatEmitter>) {
        self.emitters.clear();
        for emitter in emitters {
            if self.emitters.len() == MAX_HEAT_EMITTERS {
                warn_once();
                break;
            }
            self.emitters.push(emitter);
        }
    }

    /// Add one emitter, unless [`MAX_HEAT_EMITTERS`] are already set.
    pub fn push(&mut self, emitter: HeatEmitter) {
        if self.emitters.len() == MAX_HEAT_EMITTERS {
            warn_once();
            return;
        }
        self.emitters.push(emitter);
    }

    /// Remove every emitter.
    pub fn clear(&mut self) {
        self.emitters.clear();
    }
}

fn warn_once() {
    // The warning is a log line, not state: it names the cap once per process.
    use std::sync::atomic::AtomicBool;
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        warn!(
            "HeatHaze holds at most MAX_HEAT_EMITTERS ({MAX_HEAT_EMITTERS}) emitters; the rest are dropped"
        );
    }
}

/// What the haze has done, for tests and hosts that wait on it.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct HeatHazeStats {
    /// Live emitters the frame uploaded, as the render world bound them: 0 when nothing drew (the
    /// last live emitter switched off included, which clears it in the same frame).
    pub emitters: u32,
    /// Draws of the pass, which is one per camera per frame it ran: a scene with two
    /// `ElementsCamera`s adds two a frame. 0 while no live emitter is followed.
    pub dispatched: u64,
}

/// One emitter as the shader reads it: the fire's foot in world units with its radius, m; the
/// strength, its flame's height above the foot and its plume's top above the foot, m.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(crate) struct HeatRecord {
    pub base: Vec4,
    pub plume: Vec4,
}

/// Uniform of `haze.wesl`. Mirrors `HeatParams` there.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub(crate) struct HeatParams {
    /// x: emitters uploaded.
    counts: UVec4,
    /// x: clock, s. y: world units per metre. z: the smallest screen radius drawn, uv.
    /// w: the largest displacement, uv.
    screen: Vec4,
    /// x: swing of the shape by the turbulence. y: tangential wobble. z: rise, plume heights/s.
    /// w: noise cells per radius.
    look: Vec4,
    /// x: peak radius, radii. y: end radius, radii. z: fade start, a share of the end radius.
    /// w: the share of the strength the plume's top keeps.
    profile: Vec4,
    /// x: displacement as a share of the plume's screen radius.
    warp: Vec4,
}

/// The emitters, parameters and buffer of this frame; extracted to the render world.
#[derive(Resource, Clone)]
pub(crate) struct HeatHazeGpu {
    pub emitters: Handle<ShaderBuffer>,
    pub params: HeatParams,
    /// At least one emitter would draw (otherwise the pass does not run).
    pub active: bool,
    /// Emitters the render world bound, for [`HeatHazeStats`].
    pub uploaded: Arc<AtomicU32>,
    /// Frames the pass drew, for [`HeatHazeStats`].
    pub dispatched: Arc<std::sync::atomic::AtomicU64>,
}

/// Main-world bookkeeping: one buffer, allocated once and rewritten every frame.
#[derive(Resource, Default)]
struct HeatHazeRuntime {
    /// The clock, s, wrapped at [`TIME_WRAP_S`].
    time: f32,
}

/// The shimmer of hot air over fires. Inserts [`HeatHaze`] and [`HeatHazeStats`] if absent.
pub struct HeatHazePlugin;

impl Plugin for HeatHazePlugin {
    fn build(&self, app: &mut App) {
        ensure_gpu_core(app);
        needs_depth_prepass(app);
        embedded_asset!(app, "haze.wesl");
        app.init_resource::<HeatHaze>()
            .init_resource::<HeatHazeStats>()
            .init_resource::<HeatHazeRuntime>()
            .add_systems(Startup, ensure_buffer)
            .add_systems(
                Update,
                upload_heat_haze.in_set(crate::ElementsSystems::Simulation),
            );
        gpu::plugin(app);
    }
}

/// The records a frame uploads and how many of them are live: the live emitters **compacted into
/// the leading slots**, the rest zeroed, so the shader's `count` heads exactly the records it
/// reads. Pure, so a test counts it with no GPU.
pub(crate) fn records(emitters: &[HeatEmitter]) -> ([HeatRecord; MAX_HEAT_EMITTERS], u32) {
    let mut out = [HeatRecord::default(); MAX_HEAT_EMITTERS];
    let mut live = 0;
    for emitter in emitters {
        if live == MAX_HEAT_EMITTERS {
            break;
        }
        if !emitter.is_live() {
            continue;
        }
        out[live] = HeatRecord {
            base: emitter.position.extend(emitter.radius),
            plume: Vec4::new(
                emitter.strength.clamp(0.0, 1.0),
                emitter.radius * FLAME_HEIGHT_PER_RADIUS,
                emitter.radius * (FLAME_HEIGHT_PER_RADIUS + HAZE_HEIGHT_PER_RADIUS),
                0.0,
            ),
        };
        live += 1;
    }
    (out, live as u32)
}

/// One storage buffer for the whole run: its size never changes, so it is rewritten in place.
fn ensure_buffer(mut commands: Commands, mut buffers: ResMut<Assets<ShaderBuffer>>) {
    let emitters = storage_buffer(
        &mut buffers,
        "elements_heat_emitters",
        vec![HeatRecord::default(); MAX_HEAT_EMITTERS],
    );
    commands.insert_resource(HeatHazeGpu {
        emitters,
        params: HeatParams::default(),
        active: false,
        uploaded: Arc::new(AtomicU32::new(0)),
        dispatched: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    });
}

#[allow(clippy::too_many_arguments)]
fn upload_heat_haze(
    time: Res<Time<Virtual>>,
    haze: Res<HeatHaze>,
    units: Res<ElementsUnits>,
    view: Res<ElementsView>,
    mut runtime: ResMut<HeatHazeRuntime>,
    mut stats: ResMut<HeatHazeStats>,
    gpu: Option<ResMut<HeatHazeGpu>>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
) {
    runtime.time = (runtime.time + time.delta_secs()) % TIME_WRAP_S;
    let Some(mut gpu) = gpu else {
        return;
    };
    // The render world reports what it bound; a pipelined frame reports the frame before.
    stats.emitters = gpu.uploaded.load(Ordering::Relaxed);
    stats.dispatched = gpu.dispatched.load(Ordering::Relaxed);
    let (data, live) = records(haze.emitters());
    gpu.active = view.entity.is_some() && live > 0;
    if !gpu.active {
        // Nothing is bound this frame (the last fire went out, or nothing is followed): the
        // report must not keep an earlier frame's count.
        gpu.uploaded.store(0, Ordering::Relaxed);
    }
    gpu.params = HeatParams {
        counts: UVec4::new(live, 0, 0, 0),
        screen: Vec4::new(
            runtime.time,
            units.per_metre(),
            MIN_SCREEN_RADIUS_UV,
            MAX_WARP_UV,
        ),
        look: Vec4::new(NOISE_SWING, NOISE_TANGENT, RISE_RATE_PER_S, NOISE_CELLS_R),
        profile: Vec4::new(
            PROFILE_PEAK_R,
            PROFILE_END_R,
            PROFILE_FADE_START,
            PLUME_TOP_SHARE,
        ),
        warp: Vec4::new(WARP_PER_RADIUS, 0.0, 0.0, 0.0),
    };
    if let Some(mut buffer) = buffers.get_mut(&gpu.emitters) {
        buffer.clear();
        buffer.extend_from_slice(&data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #50, test (a): the list becomes the records the pass's storage buffer holds, and the
    /// buffer is always MAX_HEAT_EMITTERS long so its size never changes.
    #[test]
    fn emitters_become_padded_records() {
        let emitters = [
            HeatEmitter::new(Vec3::new(1.0, 0.0, 2.0), 0.5, 0.75),
            HeatEmitter::new(Vec3::new(-3.0, 1.0, 0.0), 1.0, 0.0),
        ];
        let (data, count) = records(&emitters);
        assert_eq!(
            data.len(),
            MAX_HEAT_EMITTERS,
            "the buffer's size never changes"
        );
        assert_eq!(count, 1, "the one live emitter is the one record");
        assert_eq!(data[0].base, Vec4::new(1.0, 0.0, 2.0, 0.5));
        assert!((data[0].plume.x - 0.75).abs() < 1e-6);
        assert!((data[0].plume.y - 0.5 * FLAME_HEIGHT_PER_RADIUS).abs() < 1e-6);
        // A strength of zero is not a record: it neither draws nor counts.
        assert_eq!(data[1], HeatRecord::default());
        assert_eq!(records(&[]).1, 0);
    }

    #[test]
    fn the_resource_is_capped_and_keeps_the_first() {
        let mut haze = HeatHaze::default();
        haze.set(
            (0..MAX_HEAT_EMITTERS + 5)
                .map(|i| HeatEmitter::new(Vec3::new(i as f32, 0.0, 0.0), 0.5, 1.0)),
        );
        assert_eq!(haze.emitters().len(), MAX_HEAT_EMITTERS);
        assert_eq!(haze.emitters()[0].position.x, 0.0);
        assert_eq!(
            haze.emitters()[MAX_HEAT_EMITTERS - 1].position.x,
            (MAX_HEAT_EMITTERS - 1) as f32
        );
        haze.clear();
        assert_eq!(haze.emitters().len(), 0);
        for _ in 0..MAX_HEAT_EMITTERS + 2 {
            haze.push(HeatEmitter::new(Vec3::ZERO, 1.0, 1.0));
        }
        assert_eq!(haze.emitters().len(), MAX_HEAT_EMITTERS);
    }

    #[test]
    fn the_default_has_no_live_emitter() {
        assert_eq!(records(&[]).1, 0);
        assert!(!HeatEmitter::new(Vec3::ZERO, 0.0, 1.0).is_live());
        assert!(!HeatEmitter::new(Vec3::ZERO, 1.0, 0.0).is_live());
        assert!(HeatEmitter::new(Vec3::ZERO, 1.0, 0.5).is_live());
    }

    /// The review's finding 1: a list with a dead emitter ahead of a live one must upload the
    /// live one into the leading slot, and `count` must hold exactly the live records. On the
    /// pre-review code the shader read slot 0 only (`count` was 1 and slot 0 was the zeroed dead
    /// record), so a fire behind an extinguished one drew nothing.
    #[test]
    fn a_dead_emitter_ahead_of_a_live_one_is_compacted_away() {
        let emitters = [
            HeatEmitter::new(Vec3::new(9.0, 0.0, 9.0), 0.0, 0.0),
            HeatEmitter::new(Vec3::new(1.0, 2.0, 3.0), 0.5, 1.0),
        ];
        let (data, count) = records(&emitters);
        assert_eq!(count, 1, "one live emitter is one record");
        assert_eq!(
            data[0].base,
            Vec4::new(1.0, 2.0, 3.0, 0.5),
            "the live one leads"
        );
        assert_eq!(data[1], HeatRecord::default(), "and nothing follows it");
    }

    /// The flame's tip is where the haze starts, so the record carries both heights and the
    /// shader leaves the flame itself alone.
    #[test]
    fn a_record_heights_the_flame_below_the_haze() {
        let (data, count) = records(&[HeatEmitter::new(Vec3::new(0.0, 1.0, 0.0), 0.4, 1.0)]);
        assert_eq!(count, 1);
        let flame_top = data[0].plume.y;
        let haze_top = data[0].plume.z;
        assert!((flame_top - 0.4 * FLAME_HEIGHT_PER_RADIUS).abs() < 1e-6);
        assert!(haze_top > flame_top, "the haze rises above the flame");
        assert!((haze_top - 0.4 * (FLAME_HEIGHT_PER_RADIUS + HAZE_HEIGHT_PER_RADIUS)).abs() < 1e-6);
    }
}
