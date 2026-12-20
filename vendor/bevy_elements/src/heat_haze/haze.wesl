// Heat haze: screen-space refraction over fires (issue #50, docs/research/heat-haze.md).
//
// A hot plume is a low-index core, so a ray through it bends away from the axis: a diverging
// lens. The pass re-samples the frame through a uv offset that grows with the transverse index
// gradient (Raffel 2015, `ε = (1/n₀) ∫ ∂n/∂y dz`), which for a Gaussian core
// `Δ(r) = Δ₀ exp(−r²/R²)` is `r exp(−r²/R²)`: nothing on the axis, a peak at `R/√2`, gone by
// about `2R`. A fullscreen uv deformation is the shipping shape (Real-Time Rendering, p. 64).
//
// The haze rises from the flame's TIP (`plume.y`) to the plume's top (`plume.z`), so the fire is
// never seen through its own haze; the amplitude is zero over the flame and ramps over the first
// `FLAME_CLEARANCE` of the plume. Each emitter's screen radius comes from a point one radius to
// the camera's right. The shape is measured in the plume's own radii, so the wobble is round at
// any aspect ratio, and the displacement is a share of the plume's screen radius, so a fire a
// kilometre off hazes fewer pixels than one at arm's length (docs/research/heat-haze.md,
// Deviations 1 and 4).
//
// The scene is PUSHED OUTWARD from the axis (a diverging lens), which in a sampler fed `uv` means
// reading INWARD: `uv - disp`, `disp` pointing away from the axis. The pass is an identity outside
// every plume's reach: a pixel with no displacement returns the source untouched, not a re-sample
// of itself.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_elements::noise::perlin3;
import bevy_render::view::View;

/// The emitters the loop reads: `MAX_HEAT_EMITTERS` in `src/heat_haze/mod.rs`, which a test holds
/// equal to this.
const HEAT_EMITTERS: u32 = 8u;

/// Where the plume's amplitude starts: this share of its height above the flame's tip. The flame
/// stands in the first `FLAME_HEIGHT_SHARE` of the plume's full height, and its own top is the
/// haze's floor, so the ramp covers a quarter of the plume: zero over the flame, full a quarter
/// of the way up.
const FLAME_CLEARANCE: f32 = 0.25;

/// A second noise lattice's offset, so the tangential wobble is not the radial one.
const WOBBLE_OFFSET: vec3<f32> = vec3<f32>(31.0, 7.0, 0.0);
/// The lattice step between two emitters' noise, so two fires' shimmer is not the same shape.
const EMITTER_LATTICE_STEP: f32 = 13.0;

struct HeatParams {
    // x: emitters uploaded (live records, compacted to the front).
    counts: vec4<u32>,
    // x: clock, s. y: world units per metre. z: the smallest screen radius drawn, uv.
    // w: the largest displacement, uv.
    screen: vec4<f32>,
    // x: swing of the shape by the turbulence. y: tangential wobble. z: rise, plume heights/s.
    // w: noise cells per radius.
    look: vec4<f32>,
    // x: peak radius, radii. y: end radius, radii. z: fade start, a share of the end radius.
    // w: the share of the strength the plume's top keeps.
    profile: vec4<f32>,
    // x: displacement as a share of the plume's screen radius.
    warp: vec4<f32>,
};

// One emitter: the fire's foot in world units with its radius, m; the strength, the flame's tip
// above the foot and the plume's top above the foot, all m.
struct HeatRecord {
    base: vec4<f32>,
    plume: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> params: HeatParams;
@group(0) @binding(2) var<storage, read> emitters: array<HeatRecord>;
@group(0) @binding(3) var depth_tex: texture_depth_2d;
@group(0) @binding(4) var smp: sampler;
@group(0) @binding(5) var src_tex: texture_2d<f32>;

/// The screen position of a world point in pixels (y down), `w` the clip w, `z` 1 in front.
fn project_heat(p_world: vec3<f32>, size: vec2<f32>) -> vec4<f32> {
    let c = view.clip_from_world * vec4<f32>(p_world, 1.0);
    let w = max(c.w, 1.0e-6);
    let ndc = c.xy / w;
    let px = vec2<f32>((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y);
    return vec4<f32>(px, c.w, select(0.0, 1.0, c.w > 0.0));
}

/// Metres from the eye to the surface seen at `uv`, a huge distance for the sky.
fn haze_surface_distance(uv: vec2<f32>, depth: f32, eye_m: vec3<f32>, units: f32) -> f32 {
    if depth <= 0.0 {
        return 1.0e9;
    }
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = view.world_from_clip * vec4<f32>(ndc, depth, 1.0);
    return distance(p.xyz / p.w / units, eye_m);
}

@fragment
fn heat_haze(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = max(vec2<f32>(textureDimensions(src_tex)), vec2<f32>(1.0));
    let units = params.screen.y;
    let eye = view.world_position / units;
    let depth = textureLoad(depth_tex, vec2<i32>(in.position.xy), 0);
    let scene_m = haze_surface_distance(in.uv, depth, eye, units);
    let right = normalize((view.world_from_view * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz);
    let p = in.uv * size;
    let min_radius = params.screen.z * min(size.x, size.y);
    let peak = params.profile.x;
    let end = params.profile.y;
    var disp = vec2<f32>(0.0);

    let count = min(params.counts.x, HEAT_EMITTERS);
    for (var i = 0u; i < HEAT_EMITTERS; i += 1u) {
        if i >= count {
            break;
        }
        let rec = emitters[i];
        let strength = rec.plume.x;
        let radius_m = rec.base.w;
        if strength <= 0.0 || radius_m <= 0.0 {
            continue;
        }
        let foot = rec.base.xyz;
        // One projection and a bounding box reject BEFORE the plume's other three: at 4K most
        // pixels are far from every fire, and projecting all of a plume's points for each of them
        // was the pass's whole cost (a full-screen pixel pays 4 matrix products an emitter).
        let foot_p = project_heat(foot, size);
        if foot_p.z < 0.5 {
            continue;
        }
        // The plume's screen radius, from the radius over the clip w and the vertical projection
        // scale: `radius_m · units` metres wide at a depth where the frame is `2·w/f` metres tall.
        let sr = radius_m * units * view.clip_from_view[1][1] * 0.5 * size.y / foot_p.z;
        if sr < min_radius {
            continue;
        }
        let reach = end * sr;
        let height_p = (rec.plume.z - rec.plume.y) * units * view.clip_from_view[1][1] * 0.5 * size.y
            / foot_p.z;
        let tip_py = foot_p.y - rec.plume.y * units * view.clip_from_view[1][1] * 0.5 * size.y
            / foot_p.z;
        if p.x < foot_p.x - reach || p.x > foot_p.x + reach
            || p.y > foot_p.y + reach
            || p.y < tip_py - height_p - reach
        {
            continue;
        }
        // A surface nearer than the plume hides it: a fire behind a wall does not haze the wall.
        if scene_m + radius_m < distance(foot / units, eye) {
            continue;
        }
        let flame_tip = foot + vec3<f32>(0.0, rec.plume.y * units, 0.0);
        let top = foot + vec3<f32>(0.0, rec.plume.z * units, 0.0);
        let tip_p = project_heat(flame_tip, size);
        let top_p = project_heat(top, size);
        if tip_p.z < 0.5 || top_p.z < 0.5 {
            continue;
        }
        // Along the haze's screen axis (`tip → top`): 0 at the flame's tip, 1 at the plume's top.
        let axis = top_p.xy - tip_p.xy;
        let axis_len2 = max(dot(axis, axis), 1.0e-6);
        let along = dot(p - tip_p.xy, axis) / axis_len2;
        if along < 0.0 || along > 1.0 + FLAME_CLEARANCE {
            continue;
        }
        let d = p - (tip_p.xy + axis * clamp(along, 0.0, 1.0));
        let r = length(d) / sr;
        if r > end {
            continue;
        }
        // The flame's own clearance: zero over the flame, full beyond `FLAME_CLEARANCE` of the
        // plume, so the fire is never refracted away by its own heat.
        let rise = smoothstep(0.0, FLAME_CLEARANCE, along) * (1.0 - step(1.0, along));
        if rise <= 0.0 {
            continue;
        }
        // `∂/∂r exp(−r²/R²)`, normalised to 1 at its peak, cut off at the end radius.
        let x = r / peak;
        let shape = x * exp(0.5 * (1.0 - x * x)) * (1.0 - smoothstep(end * params.profile.z, end, r));
        // Convection: the pattern rises at `look.z` plume heights a second, each emitter with its
        // own lattice offset in z.
        let q = vec3<f32>(
            d.x / sr * params.look.w,
            d.y / sr * params.look.w + params.screen.x * params.look.z,
            f32(i) * EMITTER_LATTICE_STEP + 1.0,
        );
        let wobble = perlin3(q);
        let slide = perlin3(q + WOBBLE_OFFSET);
        let height = 1.0 - (1.0 - params.profile.w) * clamp(along, 0.0, 1.0);
        let amp = shape * height * rise * strength * (1.0 + params.look.x * wobble);
        let len = length(d);
        let radial = select(vec2<f32>(0.0), d / max(len, 1.0e-4), len > 1.0e-4);
        let tangent = vec2<f32>(-radial.y, radial.x);
        disp += (radial + tangent * (params.look.y * slide)) * (amp * sr * params.warp.x);
    }
    // Outside every plume this IS the source: no sample, no rounding, no drift of the frame.
    if dot(disp, disp) <= 0.0 {
        return textureLoad(src_tex, vec2<i32>(in.position.xy), 0);
    }
    let limit = params.screen.w * size;
    // A diverging lens: the background is pushed outward, so the sampled coordinate moves inward.
    let warped = clamp(
        in.uv - clamp(disp, -limit, limit) / size,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    let c = textureSampleLevel(src_tex, smp, warped, 0.0);
    return vec4<f32>(c.rgb, c.a);
}
