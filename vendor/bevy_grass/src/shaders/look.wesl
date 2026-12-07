//! bevy_grass::shaders::look — a blade's colour and material, shared by the
//! forward pass and the deferred G-buffer, so the two look the same.
//!
//! The per-vertex terms travel to the fragment as a `Look`, packed into two
//! `vec4` varyings that both passes declare once and never change: a new term
//! is computed in `blade_look`, packed here and read here, so it touches this
//! file (and `blade.wesl` if it comes from the geometry), not the entry
//! points.
//!
//! The optional terms are compiled in only when some field uses them, so a
//! game that uses none pays nothing for them:
//!
//! * `GRASS_GROUND_TINT`: roots blend toward the ground's colour.
//! * `GRASS_SHEEN`: rough specular on the upper half of the blade.
//! * `GRASS_TOON`: flat toon bands (forward only).
//! * `GRASS_SHAPE`: heads, in their own colour.
//! * `GRASS_VARIATION`: colour patches, dry tips and dead blades.
//!
//! Grass logic only: what Bevy's lighting makes of the surface is in
//! `bevy_bridge`.

import package::shaders::bevy_bridge::GrassSurface;
import package::shaders::common::{Field, Instance, instance_random, straw_of};
import package::shaders::blade::{noise_texture, noise_sampler};

/// Base colour and translucency of a blade at height `t` (0 root, 1 tip).
fn blade_color(instance: Instance, field: Field, t: f32) -> vec4<f32> {
    // Dark roots to bright tips. Brightness varies mostly per clump and a
    // little per blade, and one clump in five is drier, toward straw: patches
    // read as natural where per-blade noise reads as static.
    let clump = instance.clump;
    let shade = mix(0.82, 1.12, clump) * (0.94 + 0.12 * instance.seed);
    let green = mix(field.root_color.rgb, field.tip_color.rgb, pow(t, 0.7)) * shade;
    let straw = vec3<f32>(dot(green, vec3<f32>(0.3, 0.59, 0.11))) * vec3<f32>(1.25, 1.1, 0.6);
    var color = mix(green, straw, 0.36 * smoothstep(0.74, 0.95, fract(clump * 5.3)));
@if(GRASS_VARIATION) {
    // VAEL fork. Subtle per-clump warmth/coolness shift (olive vs sage) so
    // neighboring tufts read with painterly gouache tonal depth.
    let clump_warmth = mix(vec3<f32>(0.95, 1.01, 1.04), vec3<f32>(1.06, 1.00, 0.91), clump);
    color *= clump_warmth;
    // Two-octave organic colour patches, turned so repeats never line up with
    // world axes.
    let at = instance.root.xz / (field.variation.x * 8.0);
    let uv = vec2<f32>(at.x * 0.83 - at.y * 0.56, at.x * 0.56 + at.y * 0.83);
    let uv2 = vec2<f32>(at.x * -0.56 - at.y * 0.83, at.x * 0.83 - at.y * 0.56) * 2.35 + vec2<f32>(0.37, 0.71);
    let n1 = textureSampleLevel(noise_texture, noise_sampler, uv, 0.0).r;
    let n2 = textureSampleLevel(noise_texture, noise_sampler, uv2, 0.0).r;
    let noise = mix(n1, n2, 0.30);
    let in_patch = field.patches.w * smoothstep(0.28, 0.72, noise);
    color *= mix(vec3<f32>(1.0), field.patches.rgb, in_patch);
    // Dry tips: the upper part of the blade, some blades more than others.
    let dry = field.variation.y * smoothstep(0.45, 1.0, t) * (0.4 + 1.2 * instance_random(instance, 0x7d1u));
    color = mix(color, straw_of(color), min(dry, 1.0));
}
@if(GRASS_SHAPE) {
    let head = field.form.w;
    var head_col = field.head.rgb;
@if(GRASS_HEAD) {
    // VAEL fork. In LOD2 (1 row, no sculpted crown), preserve a hint of the
    // flower heart in the distant tip tint so wildflower meadows keep their
    // painterly colour drifts to the horizon.
    let heart_mix = f32(field.access.y) / 1000.0;
    head_col = select(head_col, mix(head_col, field.crown.rgb, 0.22 * heart_mix), field.crown.w > 0.0);
}
    color = select(color, head_col, head > 0.0 && t >= 1.0 - 0.5 * head - 1e-4);
}
@if(GRASS_VARIATION) {
    // Dead blades, head and all.
    let dead = instance_random(instance, 0x7d2u) < field.variation.z;
    color = select(color, straw_of(color) * 0.85, dead);
}
@if(GRASS_GROUND_TINT)
    // The lowest third of the blade blends toward the ground's colour, so the
    // field sits in the terrain instead of on it.
    color = mix(color, field.ground.rgb, field.ground.w * (1.0 - smoothstep(0.0, 0.35, t)));
    return vec4<f32>(color, field.tip_color.w);
}

/// Fake ambient occlusion at height `t`: the surrounding blades shade the
/// roots.
fn blade_occlusion(field: Field, t: f32) -> f32 {
    return mix(1.0 - field.motion.w, 1.0, smoothstep(0.0, 0.6, t));
}

/// The style's optional terms: x specular, y toon bands (0 for physically
/// based shading).
fn blade_style(field: Field) -> vec2<f32> {
    return field.look.xy;
}

/// How much of a blade's sheen shows at height `t`, for a style whose
/// specular is `specular`: only the upper half catches the light. Computed
/// per vertex: passing the height and the style to the fragment instead cost
/// 20–30% more of the sheen's time.
fn blade_sheen(specular: f32, t: f32) -> f32 {
    return specular * smoothstep(0.4, 0.8, t);
}

/// What a blade looks like at one point: the per-vertex terms, interpolated
/// to the fragment through `color` and `look_terms`.
struct Look {
    /// rgb: base colour; a: the style's translucency.
    color: vec4<f32>,
    /// Fake ambient occlusion (`blade_occlusion`).
    occlusion: f32,
    /// How much sheen shows (`blade_sheen`); 0 without `GRASS_SHEEN`.
    sheen: f32,
}

/// Every per-vertex term of the blade at height `t`.
fn blade_look(instance: Instance, field: Field, t: f32) -> Look {
    var look = Look(blade_color(instance, field, t), blade_occlusion(field, t), 0.0);
@if(GRASS_SHEEN)
    look.sheen = blade_sheen(blade_style(field).x, t);
    return look;
}

/// The terms besides the colour, as one varying: x occlusion, y sheen; z and
/// w, where the pixel lies in a round head (`GRASS_HEAD`, VAEL fork), and
/// constants otherwise.
fn look_terms(look: Look, crown_uv: vec2<f32>) -> vec4<f32> {
    // WGSL does not let a swizzle be assigned to: the pair is built first.
    var place = vec2<f32>(0.0);
@if(GRASS_HEAD)
    place = crown_uv;
    return vec4<f32>(look.occlusion, look.sheen, place.x, place.y);
}

/// VAEL fork. What a sculpted head is painted with, constant across a blade:
/// `rgb` is the subtly varied head pigment (straw on a dead blade); `w` encodes
/// the crown mode without extra varyings:
/// - `0.0`: no fork crown (plain blade or upstream spike)
/// - `1.0 + petals` (1..16): sculpted flower blossom (0 = round, 4..12 = petals)
/// - `20.0`: multi-tiered floral spire (lavender, sage, foxglove)
/// - `30.0`: sculpted grain ear / seed plume (wheat, foxtail, reed)
fn crown_head(instance: Instance, field: Field) -> vec4<f32> {
    let bloom_var = 0.90 + 0.20 * instance.seed;
    let warm_shift = mix(vec3<f32>(0.97, 0.99, 1.03), vec3<f32>(1.04, 1.00, 0.94), instance.clump);
    var color = field.head.rgb * bloom_var * warm_shift;
@if(GRASS_VARIATION)
    color = select(color, straw_of(color) * 0.85, instance_random(instance, 0x7d2u) < field.variation.z);
    var mode = 0.0;
    if field.form.w > 0.0 {
        if field.crown.w > 0.0 {
            let petals = field.access.w & 0xfu;
            mode = 1.0 + f32(petals);
        } else if ((field.access.w >> 12u) & 0xfu) > 0u {
            mode = 20.0;
        } else if field.access.z > 0u {
            mode = 30.0;
        }
    }
    return vec4<f32>(color, mode);
}

/// VAEL fork. Secondary crown parameters: for a flower blossom, `rgb` is the
/// heart pigment and `w` its radius fraction; for a spire, `rgb` is the calyx/
/// bract tint and `w` the tier count; for a grain ear, `w` is its bulge.
fn crown_heart(field: Field) -> vec4<f32> {
    let tiers = (field.access.w >> 12u) & 0xfu;
    if field.crown.w <= 0.0 && tiers > 0u {
        return vec4<f32>(field.crown.rgb, f32(tiers));
    }
    if field.crown.w <= 0.0 && field.access.z > 0u {
        return vec4<f32>(field.crown.rgb, f32(field.access.z) / 1000.0);
    }
    return vec4<f32>(field.crown.rgb, f32(field.access.y) / 1000.0);
}

/// VAEL fork. Painterly fragment shading for sculpted flowers, multi-tiered
/// floral spires and grain ears. Never calls `discard` (preserves Early-Z) and
/// keeps outer petal silhouettes purely petal-coloured with zero green fringe.
fn crown_color(base: vec3<f32>, uv: vec2<f32>, head: vec4<f32>, heart: vec4<f32>) -> vec3<f32> {
    // Compute derivatives in uniform control flow before any branches (WGSL).
    let dist = length(uv);
    let edge = fwidth(dist) + 1e-4;
    if head.w < 0.5 {
        return base;
    }
    // 1. Sculpted grain ear / seed plume (wheat, foxtail, reed, cattail).
    if head.w >= 25.0 {
        if uv.y < -0.5 {
            return base;
        }
        let u = clamp(uv.y, 0.0, 1.0);
        let x = abs(uv.x);
        let grain = 0.5 + 0.5 * sin(u * 34.0 + x * 5.2);
        let tone = mix(0.84, 1.12, smoothstep(0.0, 0.90, u)) * mix(0.88, 1.08, grain);
        let round_shade = 1.0 - 0.16 * x * x;
        let ear = head.rgb * tone * round_shade;
        return mix(base, ear, smoothstep(0.0, 0.08, u));
    }
    // 2. Multi-tiered floral spire (lavender, meadow sage, foxglove).
    if head.w >= 19.5 {
        if uv.y < -0.5 {
            return base;
        }
        let u = clamp(uv.y, 0.0, 1.0);
        let x = abs(uv.x);
        let tiers = max(heart.w, 1.0);
        let whorl = 0.5 + 0.5 * sin(u * tiers * 6.283185307 - 1.1);
        let floret_mask = smoothstep(0.18, 0.56, whorl);
        let bud_shade = mix(1.08, 0.78, smoothstep(0.66, 1.0, u));
        let round_shade = 1.0 - 0.20 * x * x;
        let spire_col = mix(heart.rgb * 0.85, head.rgb * bud_shade, floret_mask) * round_shade;
        return mix(base, spire_col, smoothstep(0.0, 0.08, u));
    }
    // 3. Sculpted flower blossom: only the stem below the calyx stays green;
    // the entire blossom polygon stays pure flower pigment right to its rim.
    let calyx = smoothstep(-1.02, -0.84, uv.y);
    if calyx <= 0.001 {
        return base;
    }
    let angle = atan2(uv.x, uv.y);
    let petal_count = floor(head.w - 1.0 + 0.5);
    let heart_r = heart.w;

    // Radial tonal gradient: rich deeper corolla throat -> vivid mid-petal ->
    // luminous sunlit petal tips (gouache / tempera brushwork feel).
    let radial_grad = mix(0.78, 1.08, smoothstep(heart_r * 0.7, 0.96, dist));
    var petal_shade = radial_grad;
    if petal_count >= 3.0 {
        let wave = 0.5 + 0.5 * cos(angle * petal_count);
        let crease = mix(0.73, 1.06, pow(wave, 0.50));
        petal_shade *= mix(1.0, crease, smoothstep(heart_r * 0.75, heart_r + 0.24, dist));
    }
    // Subtle dark corolla throat ring anchoring the pollen heart.
    let throat_ring = exp(-pow((dist - heart_r) * 8.5, 2.0));
    let petal_col = head.rgb * petal_shade * mix(1.0, 0.78, throat_ring * step(0.02, heart_r));

    // Raised textured pollen heart dome.
    let to_heart = select(0.0, 1.0 - smoothstep(heart_r - edge, heart_r + edge * 0.5, dist), heart_r > 0.005);
    let hr = clamp(dist / max(heart_r, 0.01), 0.0, 1.0);
    let pollen = (0.80 + 0.28 * (1.0 - hr * hr)) * (0.94 + 0.06 * sin(angle * 11.0) * sin(hr * 9.0));
    let heart_col = heart.rgb * pollen;

    let bloom = mix(petal_col, heart_col, to_heart);
    return mix(base, bloom, calyx);
}

/// The `Look` back from its two varyings. A term whose feature is off is a
/// constant here, not the interpolated zero, so the compiler folds it away as
/// it did before the terms were packed.
fn unpack_look(color: vec4<f32>, terms: vec4<f32>) -> Look {
    var look = Look(color, terms.x, 0.0);
@if(GRASS_SHEEN)
    look.sheen = terms.y;
    return look;
}

/// The highest reflectance a blade is given. Bevy raises a surface's
/// reflectance at grazing angles (`f90`) to full at about 0.355, and a blade
/// that swayed into the mirror angle of a low sun then flashed white for a
/// frame. At 0.3 the grazing reflectance stays near 0.7.
const GLINT_REFLECTANCE: f32 = 0.3;

/// The most `normal_spread` widens the sheen, as a squared GGX roughness:
/// enough to tame a blade a pixel wide without turning near blades matte.
const MAX_SPREAD: f32 = 0.18;

/// How far the blade's normal turns across one pixel, as a squared GGX
/// roughness to widen the sheen by (Tokuyoshi and Kaplanyan's specular
/// antialiasing). A blade a pixel or two wide turns its rounded normal
/// through about 60° inside a pixel, and a narrow sheen sampled once there
/// lit single pixels white as the blade swayed. `normal` is the
/// interpolated, unflipped vertex normal: a two-sided face's flip would read
/// as a turn. Only with sheen (`GRASS_SHEEN`): a matte blade has no narrow
/// lobe to tame, and the derivatives cost about 5% of grass cost.
fn normal_spread(normal: vec3<f32>) -> f32 {
    var spread = 0.0;
@if(GRASS_SHEEN) {
    let dx = dpdx(normal);
    let dy = dpdy(normal);
    spread = min(0.5 * (dot(dx, dx) + dot(dy, dy)), MAX_SPREAD);
}
    return spread;
}

/// The blade's surface for Bevy's lighting (`grass_pbr_input`). `normal` is
/// the side being lit; `spread` is `normal_spread`.
fn blade_surface(
    look: Look,
    normal: vec3<f32>,
    spread: f32,
    frag_coord: vec4<f32>,
    world_position: vec4<f32>,
    is_orthographic: bool,
) -> GrassSurface {
    // With sheen, the upper blade is glossier and reflects more, so wind
    // waves show as a moving sheen. Without, the whole blade is a matte leaf.
    // The sheen's lobe is widened by `spread` (squared roughnesses add).
    let alpha = (0.7 - 0.25 * look.sheen) * (0.7 - 0.25 * look.sheen);
    return GrassSurface(
        look.color.rgb,
        sqrt(sqrt(min(alpha * alpha + spread, 1.0))),
        min(0.25 + 0.45 * look.sheen, GLINT_REFLECTANCE),
        look.occlusion,
        normal,
        frag_coord,
        world_position,
        is_orthographic,
    );
}

/// How much of the direct light a backlit face gets: the light that passed
/// through the blade, dimmed by its translucency and tinted by its colour.
fn transmitted(color: vec4<f32>) -> vec3<f32> {
    return color.a * min(color.rgb * 2.0, vec3<f32>(1.0));
}

/// Flat toon bands: the light a surface receives, relative to its colour,
/// rounded to `bands` levels.
fn toon(lit: vec3<f32>, base: vec3<f32>, bands: f32) -> vec3<f32> {
    let weights = vec3<f32>(0.2126, 0.7152, 0.0722);
    let level = dot(lit, weights) / max(dot(base, weights), 1e-4);
    return base * (floor(level * bands + 0.5) / bands);
}
