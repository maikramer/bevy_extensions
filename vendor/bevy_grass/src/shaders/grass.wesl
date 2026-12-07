//! bevy_grass::shaders::grass — the main pass: blades lit by Bevy's own PBR
//! functions (through `bevy_bridge`), so grass receives every light, shadow,
//! fog and tonemapping setting the rest of the scene does.

import package::shaders::bevy_bridge::{
    view_world_from_view, view_clip_from_view, view_clip_from_world, view_viewport_width,
    view_is_orthographic, faces_away_from_sun, sun_direction, ambient_light, grass_pbr_input,
    grass_lit, grass_post,
};
import package::shaders::blade::{blade_ref, blade_vertex, current_eye, fields};
import package::shaders::look::{
    blade_look, blade_style, look_terms, unpack_look, normal_spread, blade_surface, transmitted, toon,
    crown_color, crown_head, crown_heart,
};

struct VertexOutput {
    /// Invariant, as in `grass_prepass`: behind a depth prepass this pass
    /// draws only where its depth equals the prepass's, and a blade the
    /// compiler rounded differently here left a hole the clear colour showed
    /// through, flashing on a few blades a frame.
    @builtin(position) @invariant position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    /// The blade's `Look`, packed by `look.wesl`.
    @location(2) look_color: vec4<f32>,
    @location(3) look_terms: vec4<f32>,
    /// Toon bands.
    @if(GRASS_TOON)
    @location(4) @interpolate(flat) bands: f32,
    /// VAEL fork. A round head: its colour and whether there is one.
    @if(GRASS_HEAD)
    @location(5) @interpolate(flat) crown_head: vec4<f32>,
    /// VAEL fork. The heart of a round head.
    @if(GRASS_HEAD)
    @location(6) @interpolate(flat) crown_heart: vec4<f32>,
}

@vertex
fn vertex(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> VertexOutput {
    let blade_at = blade_ref(vertex_index, instance_index);
    let blade = blade_vertex(
        blade_at,
        current_eye(view_world_from_view(), view_clip_from_view(), view_clip_from_world(), view_viewport_width()),
    );
    let field = fields[blade_at.instance.field];

    var out: VertexOutput;
    out.world_position = vec4<f32>(blade.world_position, 1.0);
    out.position = view_clip_from_world() * out.world_position;
    out.world_normal = blade.normal;
    let look = blade_look(blade_at.instance, field, blade.t);
    out.look_color = look.color;
    out.look_terms = look_terms(look, blade.crown_uv);
@if(GRASS_TOON)
    out.bands = blade_style(field).y;
@if(GRASS_HEAD) {
    out.crown_head = crown_head(blade_at.instance, field);
    out.crown_heart = crown_heart(field);
}
    return out;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    // Blades are two-sided: the back face is lit with the flipped normal.
    let normal = normalize(in.world_normal) * select(-1.0, 1.0, is_front);

    // Translucency, approximated so that it costs no second light or shadow
    // evaluation: a face turned away from the sun is lit as its sunward side
    // (the same shadow lookup, so shade still darkens it), and the direct
    // part of that light is dimmed and tinted by the blade, as light that
    // passed through it. The ambient part is estimated (Bevy's ambient term
    // for a diffuse surface) and kept whole. Branch-free: branches here cost
    // more than the arithmetic.
    let backlit = faces_away_from_sun(normal);
    let lit_side = select(normal, -normal, backlit);
    var look = unpack_look(in.look_color, in.look_terms);
@if(GRASS_HEAD) {
    look.color = vec4<f32>(crown_color(look.color.rgb, in.look_terms.zw, in.crown_head, in.crown_heart), look.color.a);
    // Velvety matte finish on flower blossoms (no plastic specular glare).
    let on_blossom = in.crown_head.w >= 1.0 && in.crown_head.w < 25.0 && in.look_terms.w > -0.9;
    look.sheen = select(look.sheen, look.sheen * 0.2, on_blossom);
}
    let pbr_input = grass_pbr_input(
        blade_surface(
            look,
            lit_side,
            normal_spread(in.world_normal),
            in.position,
            in.world_position,
            view_is_orthographic(),
        ),
    );

    let lit = grass_lit(pbr_input);
    let ambient = ambient_light() * look.color.rgb * look.occlusion;
    let direct = max(lit.rgb - ambient, vec3<f32>(0.0));
    let through = select(vec3<f32>(1.0), transmitted(look.color), backlit);
    var color = min(ambient, lit.rgb) + direct * through;
    // VAEL fork. Shadow-aware view-dependent sunlit subsurface forward
    // scattering: sunlit blade tips and petals glow warmly when looking toward
    // the sun, while shaded blades stay anchored in shadow (`direct == 0`).
    let sun_dir = sun_direction();
    if dot(sun_dir, sun_dir) > 0.5 {
        let sss_lobe = pow(max(dot(-pbr_input.V, sun_dir), 0.0), 3.2);
        let tip_glow = sss_lobe * look.occlusion * look.occlusion * 0.42;
        color += direct * transmitted(look.color) * tip_glow;
    }
@if(GRASS_TOON)
    // Toon styles round the light to flat bands.
    color = select(color, toon(color, look.color.rgb, in.bands), in.bands > 0.5);
    return grass_post(pbr_input, vec4<f32>(color, lit.a));
}
