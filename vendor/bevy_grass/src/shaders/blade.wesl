//! bevy_grass::shaders::blade — what every grass draw needs to turn one
//! 16-byte instance and a vertex index into a point on a blade.
//! Bindings are group 2 in every grass draw pipeline.

import package::shaders::common::{
    Frame, View, Field, Instance, TAU, WIDTH_RANGE, LOD_VERTEX_STRIDE, unpack, blade_curve, lod_rows,
    instance_random,
};
import package::shaders::wind::{Wind, wind_flutter};

@group(2) @binding(0) var<uniform> frame: Frame;
/// The camera whose blades these are, even when a light view draws them.
@group(2) @binding(1) var<uniform> grass_view: View;
@group(2) @binding(2) var<storage, read> instances: array<vec4<u32>>;
@group(2) @binding(3) var<storage, read> fields: array<Field>;
/// Smooth noise, wrapping: the gust noise, which colour patches come from.
@group(2) @binding(4) var noise_texture: texture_2d<f32>;
@group(2) @binding(5) var noise_sampler: sampler;
@group(2) @binding(6) var<uniform> wind: Wind;

/// One vertex of one blade, before it is placed: which blade, which LOD and
/// which vertex of its strip.
struct BladeRef {
    instance: Instance,
    lod: u32,
    /// The vertex within the LOD's strip.
    local: u32,
}

/// Decodes vertex `vertex_index` of instance `instance_index`.
///
/// The draw for bucket `b` drawing LOD `l` passes
/// `base_vertex = (3b + l) * LOD_VERTEX_STRIDE`, which is how both are known
/// here without `first_instance`.
fn blade_ref(vertex_index: u32, instance_index: u32) -> BladeRef {
    let code = vertex_index / LOD_VERTEX_STRIDE;
    let bucket = code / 3u;
    var out: BladeRef;
    out.lod = code % 3u;
    out.local = vertex_index % LOD_VERTEX_STRIDE;
    out.instance = unpack(
        instances[grass_view.bucket_base[bucket] + instance_index],
        grass_view.instance_origin,
        grass_view.limits.w,
    );
    return out;
}

/// The eye a blade is built for, and when.
struct BladeEye {
    /// The camera the blade turns toward when edge-on.
    position: vec3<f32>,
    forward: vec3<f32>,
    is_orthographic: bool,
    clip_from_world: mat4x4<f32>,
    /// `2 / (clip_from_view[0][0] * viewport width)`: times a point's
    /// clip-space `w`, the metres one pixel covers there. 0 skips the
    /// minimum-width rule (shadow passes).
    pixel_scale: f32,
    /// Build the blade as it stood last frame (last frame's bend and clock),
    /// for motion vectors. `position`, `forward` and `clip_from_world` should
    /// then be last frame's too.
    previous: bool,
}

/// A vertex of a blade.
struct BladeVertex {
    world_position: vec3<f32>,
    normal: vec3<f32>,
    /// 0 at the root, 1 at the tip.
    t: f32,
    /// VAEL fork. Where the vertex lies in a round head: x across it, y up
    /// it, 1 at its rim. (0, -3) when the blade has none: far outside any.
    crown_uv: vec2<f32>,
}

/// Places a vertex of a blade for `eye`.
fn blade_vertex(blade: BladeRef, eye: BladeEye) -> BladeVertex {
    let instance = blade.instance;
    let field = fields[instance.field];
    let height = instance.height * field.shape.y;
    let root_width = instance.width * WIDTH_RANGE * field.shape.z;

    let rows = lod_rows(frame, blade.lod);
    let is_tip = blade.local >= 2u * rows;
    let row = select(blade.local / 2u, rows, is_tip);
    var t = f32(row) / f32(rows);
    let side = select(f32(blade.local % 2u) - 0.5, 0.0, is_tip);

    // The shape (`GRASS_SHAPE`): without it, every term below is the plain
    // blade's.
    var twist = 0.0;
    var droop = 0.0;
    var fold = 0.0;
    var in_head = false;
    // VAEL fork. Whether this blade has a sculpted head (`GRASS_HEAD`):
    // round/petaled blossom (LOD0 9-vert or 7-vert, LOD1 diamond), multi-tier
    // floral spire, or bulging grain ear.
    var crowned = false;
    var crown_first = 0u;
    var crown_rows = 0u;
    var on_crown = false;
@if(GRASS_SHAPE) {
    let form = field.form;
    // Each blade twists its own way and droops its own amount; tall blades
    // droop the most.
    twist = form.x * TAU * (instance_random(instance, 0x7c1u) * 2.0 - 1.0);
    droop = form.y * instance_random(instance, 0x7c2u) * (0.5 + 0.5 * instance.height);
    fold = form.z;
    // A head takes the last row and the tip: the row moves up to the
    // head's widest point, and the stem's rows spread out below it.
    let has_head = form.w > 0.0 && rows > 1u;
    let top = 1.0 - 0.5 * form.w;
    t = select(t, select(f32(row) / f32(rows - 1u) * top, 1.0, is_tip), has_head);
    in_head = form.w > 0.0 && (is_tip || (has_head && row == rows - 1u));
@if(GRASS_HEAD) {
    // VAEL fork. Round/petaled flowers keep sculpted heads in both LOD0
    // (9-vertex cupped star/blossom for rows >= 6, 7-vertex for rows == 5)
    // and LOD1 (4-vertex diamond blossom for rows >= 3). Spires and ears use
    // the upper 4 (or 3) rows + tip in LOD0.
    let shape = field.crown.w;
    let bulge = f32(field.access.z) / 1000.0;
    let tiers = (field.access.w >> 12u) & 0xfu;
    let is_round = shape > 0.0;
    let is_spire = !is_round && tiers > 0u;
    let is_ear = !is_round && !is_spire && bulge > 0.0;
    crowned = has_head && ((is_round && rows >= 3u) || ((is_spire || is_ear) && rows > 4u));
    if crowned {
        if is_round {
            if rows >= 6u {
                crown_rows = 4u;
            } else if rows == 5u {
                crown_rows = 3u;
            } else {
                crown_rows = 1u;
            }
        } else {
            crown_rows = select(3u, 4u, rows >= 6u);
        }
        crown_first = rows - crown_rows;
        on_crown = is_tip || row >= crown_first;
        in_head = on_crown;
        let stem_denom = max(f32(crown_first - 1u), 1.0);
        let stem_t = f32(row) / stem_denom * (1.0 - form.w);
        t = select(stem_t, 1.0, on_crown);
    }
}
}

    // The blade's flat side faces `facing`. As it turns edge-on to the eye it
    // is rotated part of the way toward it, so a field seen side-on does not
    // thin out to lines.
    var to_eye = select(eye.position.xz - instance.root.xz, -eye.forward.xz, eye.is_orthographic);
    to_eye = select(vec2<f32>(0.0, 1.0), normalize(to_eye), dot(to_eye, to_eye) > 1e-8);
    let yaw = instance.facing * TAU;
    var face = vec2<f32>(sin(yaw), cos(yaw));
    let facing_eye = dot(face, to_eye);
    let edge_on = 1.0 - abs(facing_eye);
    face = normalize(mix(face, to_eye * select(-1.0, 1.0, facing_eye >= 0.0), edge_on * grass_view.limits.z));
    // The blade leans and bends one way along its length; twist turns only
    // its cross-section, and a head turns to face the eye.
    var turned = face;
@if(GRASS_SHAPE) {
    let c = cos(twist * t);
    let s = sin(twist * t);
    turned = select(vec2<f32>(face.x * c + face.y * s, face.y * c - face.x * s), to_eye, in_head);
}
    let across = vec3<f32>(turned.y, 0.0, -turned.x);

    let bend = select(instance.bend, instance.previous_bend, eye.previous);
    let curve = blade_curve(height, face * field.motion.x + bend, droop);
    let u = 1.0 - t;
    var point = curve[0] * (u * u) + curve[1] * (2.0 * u * t) + curve[2] * (t * t);
    let tangent = normalize((curve[1] - curve[0]) * (2.0 * u) + (curve[2] - curve[1]) * (2.0 * t) + vec3<f32>(0.0, 1e-5, 0.0));

    // Flutter: a small, fast shiver near the tip of full-detail blades.
    if blade.lod == 0u {
        let time = select(frame.time, frame.previous_time, eye.previous);
        point += across * wind_flutter(wind, instance.seed, t, height, time) * (1.0 - field.motion.z);
    }

    // Widen blades narrower than the camera's minimum on-screen width, keeping
    // the taper; sub-pixel blades shimmer.
    let metres_per_pixel = (eye.clip_from_world * vec4<f32>(instance.root, 1.0)).w * eye.pixel_scale;
    let widen = max(1.0, grass_view.min_width_px * metres_per_pixel / max(root_width, 1e-6));
    var profile = 1.0 - pow(t, 1.4);
@if(GRASS_SHAPE) {
    // VAEL fork. Botanical leaf silhouette (`leaf_taper`): narrow petiole at
    // the soil, fuller mid-blade belly, graceful tip for clovers and ferns.
    let leaf = f32((field.access.w >> 16u) & 0xffu) / 255.0;
    if leaf > 0.0 {
        let tt = clamp(t, 0.0, 1.0);
        let leaf_profile = (0.24 + 0.92 * sin(pow(tt, 0.72) * 3.14159265)) * (1.0 - pow(tt, 4.0));
        profile = mix(profile, leaf_profile, leaf);
    }
}
    var width = root_width * widen * profile;
    // Rounded normals: each edge tilts its normal outward by about 30°, so the
    // flat strip shades like a curved leaf.
    var cup = 0.577;
@if(GRASS_SHAPE) {
    // Folding narrows the blade face-on and turns the edges' normals inward,
    // as the two halves of a V face apart.
    width *= 1.0 - 0.4 * fold;
    cup = 0.577 * (1.0 - 2.0 * fold);
    // The head row is the head's widest point, as wide as the head, which
    // grows with the blade (and with distance, as the blade does).
    let head_width = field.head.w * instance.width * WIDTH_RANGE * widen;
    width = select(width, max(width, head_width), in_head);
}

    var out: BladeVertex;
    out.t = t;
    let normal = normalize(cross(across, tangent));
    out.normal = normalize(normal + across * side * 2.0 * cup);
    out.world_position = instance.root + point + across * side * width;
    out.crown_uv = vec2<f32>(0.0, -3.0);
@if(GRASS_HEAD) {
    if crowned {
        let level = select(0u, row - crown_first, row >= crown_first);
        crown_vertex(
            field, instance, eye, curve, across, cup, on_crown, is_tip, level, crown_rows, side, height, widen, &out,
        );
    }
}
    return out;
}

/// VAEL fork. The spine of a blade at `t` of its length, relative to its
/// root: what `blade_vertex` works out for its own rows.
fn spine_at(curve: array<vec3<f32>, 3>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    return curve[0] * (u * u) + curve[1] * (2.0 * u * t) + curve[2] * (t * t);
}

/// VAEL fork. The direction the spine of a blade takes at `t` of its length.
fn spine_direction(curve: array<vec3<f32>, 3>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    return normalize((curve[1] - curve[0]) * (2.0 * u) + (curve[2] - curve[1]) * (2.0 * t) + vec3<f32>(0.0, 1e-5, 0.0));
}

/// One seventh of a turn: fallback 7-sided head for 5-row LOD0 meshes. VAEL fork.
const HEAD_CORNER_TURN: f32 = 0.8975979;

/// VAEL fork. Monotone Y-strip 9-vertex flower silhouette coordinate and cup
/// depth (`xy` in blossom UV, `z` cup lift 0..1) for row `level` (0..3) + tip.
fn blossom_9_point(petals: u32, is_tip: bool, level: u32, side: f32) -> vec3<f32> {
    let sx = select(-1.0, 1.0, side > 0.0);
    if petals == 4u {
        // Broad 4-petal poppy / anemone silhouette.
        if is_tip {
            return vec3<f32>(0.0, 0.88, 0.45);
        }
        if level == 0u {
            return vec3<f32>(sx * 0.72, -0.76, 1.0);
        }
        if level == 1u {
            return vec3<f32>(sx * 0.98, -0.22, 0.85);
        }
        if level == 2u {
            return vec3<f32>(sx * 0.78, 0.14, 0.25);
        }
        return vec3<f32>(sx * 0.92, 0.66, 1.0);
    }
    if petals >= 3u {
        // 5-petal star (sharp notches for 5-petal buttercup/wildflower, gentler
        // scallops for 6+ petal daisies/cornflowers).
        let notch = select(0.84, 0.72, petals <= 5u);
        if is_tip {
            return vec3<f32>(0.0, 1.05, 1.0);
        }
        if level == 0u {
            return vec3<f32>(sx * 0.60, -0.80, 1.0);
        }
        if level == 1u {
            return vec3<f32>(sx * (0.95 * notch), -0.24, 0.20);
        }
        if level == 2u {
            return vec3<f32>(sx * 1.02, 0.32, 1.0);
        }
        return vec3<f32>(sx * (0.60 * notch), 0.62, 0.20);
    }
    // Smooth 9-sided round corolla when `petals == 0`.
    if is_tip {
        return vec3<f32>(0.0, 1.0, 0.7);
    }
    if level == 0u {
        return vec3<f32>(sx * 0.48, -0.86, 0.7);
    }
    if level == 1u {
        return vec3<f32>(sx * 0.90, -0.40, 0.7);
    }
    if level == 2u {
        return vec3<f32>(sx * 0.96, 0.22, 0.7);
    }
    return vec3<f32>(sx * 0.62, 0.76, 0.7);
}

/// VAEL fork. Places a vertex of a sculpted flower blossom, multi-tiered floral
/// spire, or bulging grain ear. Preserves Early-Z (zero discard) and works
/// identically across forward, deferred, depth/normal/motion prepasses and
/// shadow maps.
fn crown_vertex(
    field: Field,
    instance: Instance,
    eye: BladeEye,
    curve: array<vec3<f32>, 3>,
    across: vec3<f32>,
    cup: f32,
    on_crown: bool,
    is_tip: bool,
    level: u32,
    crown_rows: u32,
    side: f32,
    height: f32,
    widen: f32,
    out: ptr<function, BladeVertex>,
) {
    let head = field.form.w;
    let reach = field.head.w * instance.width * WIDTH_RANGE * widen;
    let tiers = (field.access.w >> 12u) & 0xfu;

    // 1. Multi-tiered floral spire (lavender, meadow sage, foxglove) or grain ear (wheat, reed).
    if field.crown.w <= 0.0 {
        if !on_crown {
            (*out).crown_uv = vec2<f32>(0.0, -2.0);
            return;
        }
        let steps = f32(crown_rows + 1u);
        let share = select(f32(level + 1u) / steps, 1.0, is_tip);
        if !is_tip {
            var half_width = 0.5 * reach;
            if tiers > 0u {
                // Scalloped blossom whorls tapering toward the bud tip.
                let env = sin(share * 3.14159265) * (1.12 - 0.34 * share);
                let whorl = 0.68 + 0.42 * abs(sin(share * f32(tiers) * 3.14159265));
                half_width *= env * whorl;
            } else {
                let bulge = f32(field.access.z) / 1000.0;
                half_width *= mix(1.0 - share, sin(share * 3.14159265), bulge);
            }
            let at = 1.0 - head + head * share;
            (*out).world_position = instance.root + spine_at(curve, at) + across * side * 2.0 * half_width;
        }
        (*out).crown_uv = vec2<f32>(select(side * 2.0, 0.0, is_tip), share);
        return;
    }

    // 2. Sculpted 3D flower blossom (LOD0 9-vertex / 7-vertex, LOD1 diamond).
    let petals = field.access.w & 0xfu;
    let cup_amount = f32((field.access.w >> 4u) & 0xffu) / 255.0;

    let foot = spine_at(curve, 1.0 - head);
    let along = spine_direction(curve, 1.0 - head);
    let to_eye_vec = eye.position - (instance.root + foot);
    let eye_dir = select(
        normalize(to_eye_vec),
        -eye.forward,
        eye.is_orthographic || dot(to_eye_vec, to_eye_vec) <= 1e-8,
    );

    // Natural 3D blossom orientation: opens toward the sky along the swaying stem
    // with per-flower random pitch/yaw, plus a gentle edge-on camera assist so
    // flowers remain full and legible from low angles without looking like
    // camera-locked stickers.
    let rx = instance_random(instance, 0x7c3u) * 2.0 - 1.0;
    let rz = instance_random(instance, 0x7c4u) * 2.0 - 1.0;
    let natural = normalize(along * 0.72 + vec3<f32>(rx * 0.34, 0.58, rz * 0.34));
    let edge_on_head = 1.0 - abs(dot(natural, eye_dir));
    let cam_pull = mix(0.26, 0.56, edge_on_head * edge_on_head) * (1.0 - 0.32 * cup_amount);
    let facing = normalize(mix(natural, eye_dir, cam_pull));

    var right = cross(along, facing);
    right = select(across, right, dot(right, right) > 1e-6);
    right = normalize(right);
    let rise = normalize(cross(facing, right));

    // Gentle per-flower roll within ±22° keeps the monotone strip upright over
    // the stem while varying every flower's silhouette angle.
    let roll = (instance_random(instance, 0x7c5u) * 2.0 - 1.0) * 0.38;
    let cr = cos(roll);
    let sr = sin(roll);
    let r_axis = right * cr + rise * sr;
    let u_axis = rise * cr - right * sr;

    // Never wider than a third of the stem's height.
    let radius = max(min(reach * 0.5, 0.34 * height), 1e-5);
    // Blossom sits just atop the stem foot; slightly forward so the stem joins
    // cleanly into the calyx behind the lower petals.
    let center = foot + u_axis * (0.94 * radius) + facing * (0.06 * radius);

    if on_crown {
        var pt = vec3<f32>(0.0, 1.0, 0.5);
        if crown_rows == 4u {
            pt = blossom_9_point(petals, is_tip, level, side);
        } else if crown_rows == 3u {
            // Fallback 7-vertex heptagon for 5-row LOD0 meshes.
            var corner = 4u;
            if !is_tip {
                corner = select(select(7u - level, level, level == 0u), level + 1u, side > 0.0);
            }
            let angle = f32(4 - i32(corner)) * HEAD_CORNER_TURN;
            pt = vec3<f32>(sin(angle), cos(angle), 0.7);
        } else {
            // LOD1 (rows == 3 or 4): 4-vertex diamond blossom preserving petals
            // and heart seamlessly across the LOD0 -> LOD1 transition.
            if is_tip {
                pt = vec3<f32>(0.0, 1.0, 0.6);
            } else {
                let sx = select(-1.0, 1.0, side > 0.0);
                pt = vec3<f32>(sx * 0.98, 0.04, 0.6);
            }
        }
        let uv = pt.xy;
        let lift = (0.08 + 0.34 * cup_amount) * pt.z * radius;
        (*out).world_position = instance.root + center + (r_axis * uv.x + u_axis * uv.y) * radius + facing * lift;
        (*out).crown_uv = uv;
        // 3D concave cupped corolla normals: outer petals curve gently inward so
        // sunlight models the bowl and inner rim instead of shading flat.
        let inward = (r_axis * uv.x + u_axis * uv.y) * (0.28 + 0.42 * cup_amount);
        (*out).normal = normalize(facing - inward);
    } else {
        // Stem vertices: map into blossom plane shifted downward below -1.02 so
        // the stem stays purely green right up to the calyx.
        let at = (*out).world_position - instance.root - center;
        let stem_uv = vec2<f32>(dot(at, r_axis), dot(at, u_axis)) / radius;
        (*out).crown_uv = vec2<f32>(stem_uv.x, min(stem_uv.y - 0.08, -1.04));
    }
}

/// The eye of a Bevy view this frame.
fn current_eye(
    world_from_view: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
    clip_from_world: mat4x4<f32>,
    viewport_width: f32,
) -> BladeEye {
    var eye: BladeEye;
    eye.position = world_from_view[3].xyz;
    eye.forward = -world_from_view[2].xyz;
    eye.is_orthographic = clip_from_view[3].w == 1.0;
    eye.clip_from_world = clip_from_world;
    eye.pixel_scale = 2.0 / (clip_from_view[0][0] * viewport_width);
    eye.previous = false;
    return eye;
}

/// The eye of a Bevy view last frame, from its previous-view uniforms.
fn previous_eye(
    view_from_world: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
    clip_from_world: mat4x4<f32>,
    viewport_width: f32,
) -> BladeEye {
    // A view transform is a rotation and a translation, so its inverse is
    // the transposed rotation: no matrix inverse in a vertex shader.
    let rotation = mat3x3<f32>(view_from_world[0].xyz, view_from_world[1].xyz, view_from_world[2].xyz);
    let world_rotation = transpose(rotation);
    var eye: BladeEye;
    eye.position = -(world_rotation * view_from_world[3].xyz);
    eye.forward = -world_rotation[2];
    eye.is_orthographic = clip_from_view[3].w == 1.0;
    eye.clip_from_world = clip_from_world;
    eye.pixel_scale = 2.0 / (clip_from_view[0][0] * viewport_width);
    eye.previous = true;
    return eye;
}
