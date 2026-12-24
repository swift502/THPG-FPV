// Prepass and shadow pass of the layered material (layers.wesl): its cut-out. Bevy's standard prepass would read the
// base StandardMaterial, which has no texture here, and draw every card as a solid quad.
//
// The prepass has only UV sets 0 and 1 (uv, uv_b): sets 2 and 3 ride in TANGENT, which it doesn't pass. A cut-out
// read from those is left out of the prepass entirely (no shadow), as before this shader.

import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d};
import bevy_render::globals::Globals;
import bevy_pbr::{
    prepass::io::{VertexOutput, FragmentOutput},
    render::{
        mesh_bindings::mesh,
        mesh_view_bindings::view,
        pbr_bindings,
        pbr_functions,
        pbr_prepass_functions,
        pbr_types,
    },
};

@if(BINDLESS)
import bevy_pbr::render::pbr_bindings::material_indices;

struct LayerParams {
    base: vec4<f32>,
    base_tint: vec4<f32>,
    alpha: vec4<f32>,
    channels: vec4<f32>,
    layer: array<vec4<f32>, 3>,
    tint: array<vec4<f32>, 3>,
    layer_alpha: array<vec4<f32>, 3>,
    normal: vec4<f32>,
    wibble: array<vec4<f32>, 2>,
}

struct LayerIndices {
    params: u32,
    base: u32, base_sampler: u32,
    layer0: u32, layer0_sampler: u32,
    mask0: u32, mask0_sampler: u32,
    layer1: u32, layer1_sampler: u32,
    mask1: u32, mask1_sampler: u32,
    layer2: u32, layer2_sampler: u32,
    mask2: u32, mask2_sampler: u32,
    alpha_mask: u32, alpha_mask_sampler: u32,
    normal: u32, normal_sampler: u32,
}

@if(BINDLESS) {
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<storage> layer_indices: array<LayerIndices>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var<storage> layer_params: array<LayerParams>;
}
@if(!BINDLESS) {
@group(constants::MATERIAL_BIND_GROUP) @binding(50) var<uniform> layer_params: LayerParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(51) var base_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(52) var base_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(65) var alpha_mask_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(66) var alpha_mask_sampler: sampler;
}

// texture k: 0 base, 7 alpha mask; gradients as in the main pass, so both pick the same mip and cut out alike
fn sample(slot: u32, k: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let mip_scale = exp2(view.mip_bias);
    let ddx = dx * mip_scale;
    let ddy = dy * mip_scale;
@if(BINDLESS) {
    let t = layer_indices[slot];
    var tex = t.base;
    var smp = t.base_sampler;
    if k == 7u { tex = t.alpha_mask; smp = t.alpha_mask_sampler; }
    return textureSampleGrad(bindless_textures_2d[tex], bindless_samplers_filtering[smp], uv, ddx, ddy);
}
@else {
    if k == 7u { return textureSampleGrad(alpha_mask_texture, alpha_mask_sampler, uv, ddx, ddy); }
    return textureSampleGrad(base_texture, base_sampler, uv, ddx, ddy);
}
}

fn get_params(slot: u32) -> LayerParams {
@if(BINDLESS)
    return layer_params[layer_indices[slot].params];
@else
    return layer_params;
}

// Match the base colour sample in layers.wesl, including its half-texel inset.
fn base_address(slot: u32, uv: vec2<f32>, bits: f32) -> vec2<f32> {
    let b = u32(bits);
    if b == 0u { return uv; }
@if(BINDLESS)
    let size = textureDimensions(bindless_textures_2d[layer_indices[slot].base]);
@else
    let size = textureDimensions(base_texture);
    let h = 0.5 / vec2<f32>(size);
    return select(uv, clamp(uv, h, 1.0 - h), (vec2(b) & vec2(1u, 2u)) != vec2(0u));
}

fn channel(v: vec4<f32>, c: f32) -> f32 {
    let i = u32(c);
    if i == 1u { return v.y; }
    if i == 2u { return v.z; }
    if i == 3u { return v.w; }
    return v.x;
}

// The prepass and shadow views' globals (Bevy's prepass view layout).
@group(0) @binding(1) var<uniform> prepass_globals: Globals;

// The base's UV offset now (layers.wesl `wibble`).
fn wibble(w: array<vec4<f32>, 2>) -> vec2<f32> {
    let t = prepass_globals.time;
    let o = vec2(w[0].x * t + w[0].y * sin(w[0].z * t + w[0].w), w[1].x * t + w[1].y * sin(w[1].z * t + w[1].w));
    return o - trunc(o);
}

// Screen-space derivatives of UV sets 0 and 1.
struct Grads {
    dx: array<vec2<f32>, 2>,
    dy: array<vec2<f32>, 2>,
}

// UV set 0 or 1 and its gradients; false for the sets the prepass lacks
fn uv_set(in: VertexOutput, g: Grads, index: f32, uv: ptr<function, vec2<f32>>, ddx: ptr<function, vec2<f32>>,
    ddy: ptr<function, vec2<f32>>) -> bool {
    let i = u32(index);
@if(VERTEX_UVS_A) {
    if i == 0u { *uv = in.uv; *ddx = g.dx[0]; *ddy = g.dy[0]; return true; }
}
@if(VERTEX_UVS_B) {
    if i == 1u { *uv = in.uv_b; *ddx = g.dx[1]; *ddy = g.dy[1]; return true; }
}
    return false;
}

fn cut_out(in: VertexOutput) {
@if(VISIBILITY_RANGE_DITHER)
    pbr_functions::visibility_range_dither(in.position, in.visibility_range_dither);

@if(MAY_DISCARD) {
    let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
@if(BINDLESS) {
    let flags = pbr_bindings::material_array[material_indices[slot].material].flags;
    let cutoff = pbr_bindings::material_array[material_indices[slot].material].alpha_cutoff;
}
@else {
    let flags = pbr_bindings::material.flags;
    let cutoff = pbr_bindings::material.alpha_cutoff;
}
    var g = Grads(array<vec2<f32>, 2>(vec2(0.0), vec2(0.0)), array<vec2<f32>, 2>(vec2(0.0), vec2(0.0)));
@if(VERTEX_UVS_A) {
    g.dx[0] = dpdx(in.uv);
    g.dy[0] = dpdy(in.uv);
}
@if(VERTEX_UVS_B) {
    g.dx[1] = dpdx(in.uv_b);
    g.dy[1] = dpdy(in.uv_b);
}
    let p = get_params(slot);
    var alpha = p.base_tint.w;
    var dx = vec2<f32>(0.0);
    var dy = vec2<f32>(0.0);
    var base_uv = vec2<f32>(0.0);
    let has_base = uv_set(in, g, p.base.x, &base_uv, &dx, &dy);
    let coord = base_address(slot, (base_uv + wibble(p.wibble)) * p.base.y, p.base.z);
    let base_dx = dpdx(coord);
    let base_dy = dpdy(coord);
    if p.alpha.x > 0.5 {
        if !has_base { discard; }
        alpha *= sample(slot, 0u, coord, base_dx, base_dy).a;
    }
@if(VERTEX_COLORS) {
    if p.alpha.y > 0.5 { alpha *= in.color.a; }
}
    if p.alpha.z >= 0.0 {
        var uv = vec2<f32>(0.0);
        if !uv_set(in, g, p.alpha.z, &uv, &dx, &dy) { discard; }
        alpha *= channel(sample(slot, 7u, uv * p.alpha.w, dx * p.alpha.w, dy * p.alpha.w), p.channels.x);
    }
    let mode = flags & pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_MASK {
        if alpha < cutoff { discard; }
    } else if alpha < 0.05 {
        discard;
    }
}
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    cut_out(in);
    var out: FragmentOutput;
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;
@if(NORMAL_PREPASS)
    out.normal = vec4(in.world_normal * 0.5 + vec3(0.5), 1.0);
@if(MOTION_VECTOR_PREPASS)
    out.motion_vector = pbr_prepass_functions::calculate_motion_vector(in.world_position, in.previous_world_position);
    return out;
}
@else
@fragment
fn fragment(in: VertexOutput) {
    cut_out(in);
}
