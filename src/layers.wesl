// Draws a material the way the game's shader composes its diffuse (converter: data/shader_recipes.json,
// glTF extras `thpg_layers`): a base layer, up to three layers lerped over it, each weighted by its
// alpha, a tint alpha, a mask texture and vertex alpha; then the vertex colour. Lighting is Bevy's.
//
// UV sets: 0 = uv, 1 = uv_b, 2 and 3 = the TANGENT attribute (xy, zw), which these meshes use to carry
// them; the vertex stage passes it through untouched instead of transforming it.

import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d};
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_bindings::mesh,
    mesh_functions,
    mesh_view_bindings::globals,
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::{
        STANDARD_MATERIAL_FLAGS_UNLIT_BIT, STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS,
        STANDARD_MATERIAL_FLAGS_ALPHA_MODE_BLEND,
    },
};

@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;

struct LayerParams {
    // uv set, scale, clamp bits (bit 0: U, bit 1: V), alpha mask clamp bits
    base: vec4<f32>,
    // rgb tint, alpha value
    base_tint: vec4<f32>,
    // texture alpha?, vertex alpha?, mask uv set (< 0: none), mask scale
    alpha: vec4<f32>,
    // mask channels: alpha mask, layer 0, 1, 2
    channels: vec4<f32>,
    // per layer: uv set, scale, kind (1: colour; 2: glaze, alpha ? (2 - weight): opaque frames around glass; 3: weight adds to alpha), clamp bits (colour + 4 * mask)
    layer: array<vec4<f32>, 3>,
    // per layer: rgb tint, alpha value
    tint: array<vec4<f32>, 3>,
    // per layer: texture alpha?, vertex alpha?, mask uv set (< 0: none), mask scale
    layer_alpha: array<vec4<f32>, 3>,
    // normal map: uv set, scale, enabled
    normal: vec4<f32>,
    // the base UV animation (running water sheets), U then V: velocity, amplitude, frequency, phase
    wibble: array<vec4<f32>, 2>,
}

// Bindless: index table at binding 100 (slots 50-68), parameters at 101, textures in the shared arrays.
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
@group(constants::MATERIAL_BIND_GROUP) @binding(53) var layer0_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(54) var layer0_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(55) var mask0_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(56) var mask0_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(57) var layer1_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(58) var layer1_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(59) var mask1_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(60) var mask1_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(61) var layer2_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(62) var layer2_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(63) var mask2_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(64) var mask2_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(65) var alpha_mask_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(66) var alpha_mask_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(67) var normal_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(68) var normal_sampler: sampler;
}

// texture k: 0 base, 1/2 layer 0 colour/mask, 3/4 layer 1, 5/6 layer 2, 7 alpha mask, 8 normal map
fn sample(slot: u32, k: u32, uv: vec2<f32>) -> vec4<f32> {
@if(BINDLESS) {
    let t = layer_indices[slot];
    var tex = t.base;
    var smp = t.base_sampler;
    switch k {
        case 1u: { tex = t.layer0; smp = t.layer0_sampler; }
        case 2u: { tex = t.mask0; smp = t.mask0_sampler; }
        case 3u: { tex = t.layer1; smp = t.layer1_sampler; }
        case 4u: { tex = t.mask1; smp = t.mask1_sampler; }
        case 5u: { tex = t.layer2; smp = t.layer2_sampler; }
        case 6u: { tex = t.mask2; smp = t.mask2_sampler; }
        case 7u: { tex = t.alpha_mask; smp = t.alpha_mask_sampler; }
        case 8u: { tex = t.normal; smp = t.normal_sampler; }
        default: {}
    }
    return textureSample(bindless_textures_2d[tex], bindless_samplers_filtering[smp], uv);
}
@else {
    switch k {
        case 1u: { return textureSample(layer0_texture, layer0_sampler, uv); }
        case 2u: { return textureSample(mask0_texture, mask0_sampler, uv); }
        case 3u: { return textureSample(layer1_texture, layer1_sampler, uv); }
        case 4u: { return textureSample(mask1_texture, mask1_sampler, uv); }
        case 5u: { return textureSample(layer2_texture, layer2_sampler, uv); }
        case 6u: { return textureSample(mask2_texture, mask2_sampler, uv); }
        case 7u: { return textureSample(alpha_mask_texture, alpha_mask_sampler, uv); }
        case 8u: { return textureSample(normal_texture, normal_sampler, uv); }
        default: { return textureSample(base_texture, base_sampler, uv); }
    }
}
}

// Inside per-material branches, implicit derivatives are not allowed: the UV gradients come from
// `Grads`, taken in uniform control flow, so mip selection and anisotropic filtering still work.
fn sample_grad(slot: u32, k: u32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
@if(BINDLESS) {
    let t = layer_indices[slot];
    var tex = t.base;
    var smp = t.base_sampler;
    switch k {
        case 1u: { tex = t.layer0; smp = t.layer0_sampler; }
        case 2u: { tex = t.mask0; smp = t.mask0_sampler; }
        case 3u: { tex = t.layer1; smp = t.layer1_sampler; }
        case 4u: { tex = t.mask1; smp = t.mask1_sampler; }
        case 5u: { tex = t.layer2; smp = t.layer2_sampler; }
        case 6u: { tex = t.mask2; smp = t.mask2_sampler; }
        case 7u: { tex = t.alpha_mask; smp = t.alpha_mask_sampler; }
        case 8u: { tex = t.normal; smp = t.normal_sampler; }
        default: {}
    }
    return textureSampleGrad(bindless_textures_2d[tex], bindless_samplers_filtering[smp], uv, ddx, ddy);
}
@else {
    switch k {
        case 1u: { return textureSampleGrad(layer0_texture, layer0_sampler, uv, ddx, ddy); }
        case 2u: { return textureSampleGrad(mask0_texture, mask0_sampler, uv, ddx, ddy); }
        case 3u: { return textureSampleGrad(layer1_texture, layer1_sampler, uv, ddx, ddy); }
        case 4u: { return textureSampleGrad(mask1_texture, mask1_sampler, uv, ddx, ddy); }
        case 5u: { return textureSampleGrad(layer2_texture, layer2_sampler, uv, ddx, ddy); }
        case 6u: { return textureSampleGrad(mask2_texture, mask2_sampler, uv, ddx, ddy); }
        case 7u: { return textureSampleGrad(alpha_mask_texture, alpha_mask_sampler, uv, ddx, ddy); }
        case 8u: { return textureSampleGrad(normal_texture, normal_sampler, uv, ddx, ddy); }
        default: { return textureSampleGrad(base_texture, base_sampler, uv, ddx, ddy); }
    }
}
}

fn texture_size(slot: u32, k: u32) -> vec2<u32> {
@if(BINDLESS) {
    let t = layer_indices[slot];
    var tex = t.base;
    switch k {
        case 1u: { tex = t.layer0; }
        case 2u: { tex = t.mask0; }
        case 3u: { tex = t.layer1; }
        case 4u: { tex = t.mask1; }
        case 5u: { tex = t.layer2; }
        case 6u: { tex = t.mask2; }
        case 7u: { tex = t.alpha_mask; }
        case 8u: { tex = t.normal; }
        default: {}
    }
    return textureDimensions(bindless_textures_2d[tex]);
}
@else {
    switch k {
        case 1u: { return textureDimensions(layer0_texture); }
        case 2u: { return textureDimensions(mask0_texture); }
        case 3u: { return textureDimensions(layer1_texture); }
        case 4u: { return textureDimensions(mask1_texture); }
        case 5u: { return textureDimensions(layer2_texture); }
        case 6u: { return textureDimensions(mask2_texture); }
        case 7u: { return textureDimensions(alpha_mask_texture); }
        case 8u: { return textureDimensions(normal_texture); }
        default: { return textureDimensions(base_texture); }
    }
}
}

// The game's per-texture address mode (bit 0: clamp U, bit 1: clamp V; otherwise wrap). The samplers
// repeat, so clamping stops half a texel inside the edge, where bilinear filtering doesn't wrap.
fn address(slot: u32, k: u32, uv: vec2<f32>, bits: f32) -> vec2<f32> {
    let b = u32(bits);
    if b == 0u {
        return uv;
    }
    let h = 0.5 / vec2<f32>(texture_size(slot, k));
    var r = uv;
    if (b & 1u) != 0u { r.x = clamp(r.x, h.x, 1.0 - h.x); }
    if (b & 2u) != 0u { r.y = clamp(r.y, h.y, 1.0 - h.y); }
    return r;
}

fn get_params(slot: u32) -> LayerParams {
@if(BINDLESS)
    return layer_params[layer_indices[slot].params];
@else
    return layer_params;
}

@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
@if(VERTEX_TANGENTS)
    out.world_tangent = vertex.tangent;
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex_in.instance_index, world_from_local[3]);
    return out;
}

// Screen-space derivatives of UV sets 0-3.
struct Grads {
    dx: array<vec2<f32>, 4>,
    dy: array<vec2<f32>, 4>,
}

fn uv_grads(in: VertexOutput) -> Grads {
    let u0 = uv_set(in, 0.0);
    let u1 = uv_set(in, 1.0);
    let u2 = uv_set(in, 2.0);
    let u3 = uv_set(in, 3.0);
    return Grads(
        array<vec2<f32>, 4>(dpdx(u0), dpdx(u1), dpdx(u2), dpdx(u3)),
        array<vec2<f32>, 4>(dpdy(u0), dpdy(u1), dpdy(u2), dpdy(u3)),
    );
}

// A texture on UV set `uv_set`, scaled by `scale`, sampled with that set's gradients.
fn sample_set(slot: u32, k: u32, g: Grads, uv_set: f32, scale: f32, uv: vec2<f32>) -> vec4<f32> {
    var dx = g.dx;
    var dy = g.dy;
    let i = min(u32(uv_set), 3u);
    return sample_grad(slot, k, uv, dx[i] * scale, dy[i] * scale);
}

fn uv_set(in: VertexOutput, index: f32) -> vec2<f32> {
    let i = u32(index);
    var uv = vec2<f32>(0.0);
@if(VERTEX_UVS_A)
    uv = in.uv;
@if(VERTEX_UVS_B) {
    if i == 1u {
        uv = in.uv_b;
    }
}
@if(VERTEX_TANGENTS) {
    if i == 2u {
        uv = in.world_tangent.xy;
    } else if i == 3u {
        uv = in.world_tangent.zw;
    }
}
    return uv;
}

// Layer textures are loaded as linear data (masks must stay linear); colours are sRGB.
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn channel(v: vec4<f32>, c: f32) -> f32 {
    let i = u32(c);
    if i == 1u { return v.y; }
    if i == 2u { return v.z; }
    if i == 3u { return v.w; }
    return v.x;
}

// Normal mapping without vertex tangents (these meshes carry UV sets in TANGENT): the tangent frame from screen-space
// derivatives of the position and the normal map's UVs (a cotangent frame). T follows +u, B +v (the game's maps: x
// along N x tangent = +u, y along its stored tangent = +v).
fn perturb_normal(n: vec3<f32>, dp1: vec3<f32>, dp2: vec3<f32>, duv1: vec2<f32>, duv2: vec2<f32>, tn: vec3<f32>) -> vec3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let len = max(dot(t, t), dot(b, b));
    // the solve's determinant, dot(dp1, dp2perp), is dropped for its sign: negative wherever the screen's derivative
    // basis is left-handed about n (wgpu's y-down framebuffer), which would flip the frame
    let det = dot(dp1, dp2perp);
    if len <= 0.0 || det == 0.0 {
        return n;
    }
    let s = inverseSqrt(len) * sign(det);
    return normalize(mat3x3<f32>(t * s, b * s, n) * tn);
}

fn vertex_alpha(in: VertexOutput) -> f32 {
    var a = 1.0;
@if(VERTEX_COLORS)
    a = in.color.a;
    return a;
}

// The base's UV offset now, as the game's vertex program moves it: vel·t + amp·sin(freq·t + phase) per axis,
// wrapped keeping its sign.
fn wibble(w: array<vec4<f32>, 2>) -> vec2<f32> {
    let t = globals.time;
    let o = vec2(w[0].x * t + w[0].y * sin(w[0].z * t + w[0].w), w[1].x * t + w[1].y * sin(w[1].z * t + w[1].w));
    return o - trunc(o);
}

@fragment
fn fragment(vertex_output: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var in = vertex_output;
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
    let params = get_params(slot);

    let base = sample(slot, 0u, address(slot, 0u, (uv_set(in, params.base.x) + wibble(params.wibble)) * params.base.y, params.base.z));
    // derivatives in uniform control flow, for the normal map below
    let normal_uv = uv_set(in, params.normal.x) * params.normal.y;
    let dp1 = dpdx(in.world_position.xyz);
    let dp2 = dpdy(in.world_position.xyz);
    let duv1 = dpdx(normal_uv);
    let duv2 = dpdy(normal_uv);
    let grads = uv_grads(in);
    var colour = srgb_to_linear(base.rgb) * params.base_tint.rgb;

    // Unused layers and masks are skipped. The branches depend only on per-material parameters, so a
    // whole draw takes the same path; explicit gradients keep sampling legal there.
    var glaze = 0.0;
    var solid = 0.0;
    for (var i = 0u; i < 3u; i++) {
        let layer = params.layer[i];
        if layer.z < 0.5 {
            continue;
        }
        let f = params.layer_alpha[i];
        let bits = u32(layer.w);
        let texel = sample_set(slot, 1u + 2u * i, grads, layer.x, layer.y,
            address(slot, 1u + 2u * i, uv_set(in, layer.x) * layer.y, f32(bits & 3u)));
        var w = params.tint[i].w;
        if f.x > 0.5 { w *= texel.a; }
        if f.y > 0.5 { w *= vertex_alpha(in); }
        if f.z >= 0.0 {
            let mask_uv = address(slot, 2u + 2u * i, uv_set(in, f.z) * f.w, f32(bits >> 2u));
            w *= channel(sample_set(slot, 2u + 2u * i, grads, f.z, f.w, mask_uv), params.channels[i + 1u]);
        }
        if layer.z > 2.5 {
            solid += w;
        } else if layer.z > 1.5 {
            glaze += 1.0 - clamp(w, 0.0, 1.0);
            continue;
        }
        colour = mix(colour, srgb_to_linear(texel.rgb) * params.tint[i].rgb, clamp(w, 0.0, 1.0));
    }

    var alpha = params.base_tint.w;
    if params.alpha.x > 0.5 { alpha *= base.a; }
    if params.alpha.y > 0.5 { alpha *= vertex_alpha(in); }
    if params.alpha.z >= 0.0 {
        let mask_uv = address(slot, 7u, uv_set(in, params.alpha.z) * params.alpha.w, params.base.w);
        alpha *= channel(sample_set(slot, 7u, grads, params.alpha.z, params.alpha.w, mask_uv), params.channels.x);
    }
    alpha = min(alpha * (1.0 + glaze) + solid, 1.0);

@if(VERTEX_COLORS)
    colour *= in.color.rgb;

    if params.normal.z > 0.5 {
        let tn = sample_grad(slot, 8u, normal_uv, duv1, duv2).rgb * 2.0 - 1.0;
        pbr_input.N = perturb_normal(pbr_input.N, dp1, dp2, duv1, duv2, tn);
    }

    pbr_input.material.base_color = vec4<f32>(colour, alpha);
    // a glazing shader's wall is matte, its glass glossy
    pbr_input.material.perceptual_roughness = mix(pbr_input.material.perceptual_roughness, 1.0, clamp(solid, 0.0, 1.0));
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    // the game's alpha test on blended materials: clear pixels don't write depth (`depth_write`)
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS) == STANDARD_MATERIAL_FLAGS_ALPHA_MODE_BLEND
        && alpha < 0.004 {
        discard;
    }

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
