// Flowing water (water.rs `FlowMaterial`): the game's water shaders on sloped and small water (fountains, falls,
// puddles). Transmissive, so it reads the scene behind (as the game's WaterCubeRefraction does); blended by vertex
// alpha only (the sheets' soft edges). Per pixel:
//   normal: the game's normal map sampled twice on UV 0, each scrolling at its velocity (UV per second, its sign picked so the pattern runs downhill) and
//     bent by the flow map (UV 1, if any) times the offset scale, the two slopes weighted by their bumps (softly
//     limited, and scaled by SLOPE: some bumps are 2, far steeper than the game draws);
//   body: clear shallow water: the scene behind, offset by the normal and barely tinted (TINT); the game's colours
//     and alpha are unused;
//   reflection: Bevy's lighting (sky, sun glints); screen-space reflections replace the sky where the reflected ray
//     meets the scene, only at High water quality (params.ssr.x).

import bevy_pbr::{
    render::{
        forward_io::{VertexOutput, FragmentOutput},
        pbr_fragment::pbr_input_from_standard_material,
        pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
        mesh_view_bindings::{view, globals, view_transmission_texture, view_transmission_sampler},
        view_transformations::{position_world_to_ndc, position_ndc_to_world, frag_coord_to_ndc, ndc_to_uv, uv_to_ndc},
        pbr_lighting as lighting,
        pbr_lighting::LAYER_BASE,
        clustered_forward,
    },
};

@if(DEPTH_PREPASS)
import bevy_pbr::render::mesh_view_bindings::depth_prepass_texture;
@if(DEPTH_PREPASS)
import bevy_pbr::ssr::raymarch::{
    depth_ray_march_new_from_depth, depth_ray_march_from_cs, depth_ray_march_to_ws_dir, depth_ray_march_march,
};
@if(ENVIRONMENT_MAP)
import bevy_pbr::light_probe::environment_map;
@if(IRRADIANCE_VOLUME)
import bevy_pbr::light_probe::irradiance_volume;
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;

struct FlowParams {
    // velocities of the two normal map samples (UV per second): first xy, second zw
    flow: vec4<f32>,
    // bump of each sample, flow map offset scale, flow map present (1) / absent (0)
    bump: vec4<f32>,
    // facing colour (rgb), alpha
    facing: vec4<f32>,
    // grazing colour (rgb), unused
    grazing: vec4<f32>,
    // screen-space reflections on (1) / off (0)
    ssr: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> params: FlowParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var normal_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var normal_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var flow_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var flow_sampler: sampler;

const F0: f32 = 0.02;
const ROUGHNESS: f32 = 0.1;
// clear shallow water: the bed shows through, barely tinted
const TINT: vec3<f32> = vec3(0.92, 0.97, 1.0);
// scale of the normal maps' slopes: calmer than the game's
const SLOPE: f32 = 0.1;
// screen-space offset of the scene behind per unit of normal tilt
const REFRACTION: f32 = 0.04;

// Normal mapping without vertex tangents: the tangent frame from screen-space derivatives (layers.wesl).
fn perturb_normal(n: vec3<f32>, dp1: vec3<f32>, dp2: vec3<f32>, duv1: vec2<f32>, duv2: vec2<f32>, tn: vec3<f32>) -> vec3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let len = max(dot(t, t), dot(b, b));
    let det = dot(dp1, dp2perp);
    if len <= 0.0 || det == 0.0 {
        return n;
    }
    let s = inverseSqrt(len) * sign(det);
    return normalize(mat3x3<f32>(t * s, b * s, n) * tn);
}

// Sign for a UV velocity so the scrolled pattern runs downhill: sampling at uv + vel?t moves it along -vel. 1 on
// level water and across slopes.
fn downhill(vel: vec2<f32>, du: vec3<f32>, dv: vec3<f32>) -> f32 {
    let lu = length(du);
    let lv = length(dv);
    if lu <= 0.0 || lv <= 0.0 {
        return 1.0;
    }
    let rise = vel.x * du.y / lu + vel.y * dv.y / lv;
    return select(1.0, -1.0, rise < -0.1 * length(vel));
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

// What Bevy's lighting added as the sky's reflection (water.wesl), so screen-space hits can stand in for it.
fn sky_reflection(P: vec3<f32>, N: vec3<f32>, V: vec3<f32>, perceptual_roughness: f32, frag: vec4<f32>) -> vec3<f32> {
    var out = vec3(0.0);
@if(ENVIRONMENT_MAP) {
    let NdotV = max(dot(N, V), 0.0001);
    let R = reflect(-V, N);
    var input: lighting::LightingInput;
    input.layers[LAYER_BASE].NdotV = NdotV;
    input.layers[LAYER_BASE].N = N;
    input.layers[LAYER_BASE].R = R;
    input.layers[LAYER_BASE].perceptual_roughness = perceptual_roughness;
    input.layers[LAYER_BASE].roughness = lighting::perceptualRoughnessToRoughness(perceptual_roughness);
    input.P = P;
    input.V = V;
    input.diffuse_color = vec3(0.0);
    input.metallic = 0.0;
    input.F0_dielectric = vec3(F0);
    input.F0_metallic = vec3(0.0);
    input.F_ab = lighting::F_AB(perceptual_roughness, NdotV);
    let view_z = dot(vec4(view.view_from_world[0].z, view.view_from_world[1].z, view.view_from_world[2].z,
        view.view_from_world[3].z), vec4(P, 1.0));
    let cluster = clustered_forward::view_fragment_cluster_index(frag.xy, view_z, false);
    var ranges = clustered_forward::unpack_clusterable_object_index_ranges(cluster);
    let env = environment_map::environment_map_light(&input, &ranges, true);
    var sky = 1.0;
    var bounce = vec3(0.0);
@if(IRRADIANCE_VOLUME) {
    let r = irradiance_volume::irradiance_volume_light(P, R, &ranges);
    sky = saturate(r.a);
    bounce = r.rgb * F0 * (1.0 - sky);
}
    out = (env.specular * sky + bounce) * view.exposure;
}
    return out;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr = pbr_input_from_standard_material(in, is_front);
    let P = in.world_position.xyz;
    let V = pbr.V;
    let t = globals.time;

    var uv = vec2(0.0);
    var bend = vec4(0.0);
@if(VERTEX_UVS_A)
    uv = in.uv;
@if(VERTEX_UVS_B) {
    if params.bump.w > 0.5 {
        bend = textureSample(flow_texture, flow_sampler, in.uv_b) * params.bump.z;
    }
}
    // gradients of the unscrolled UVs: the wrap below would break the derivatives
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    // world directions of +u and +v, so each map's pattern can run downhill
    let dp1 = dpdx(P);
    let dp2 = dpdy(P);
    let dp2perp = cross(dp2, pbr.world_normal);
    let dp1perp = cross(pbr.world_normal, dp1);
    // the frame comes out mirrored when screen y runs down (WGSL's dpdy): orient it by the screen's handedness
    let hand = sign(dot(cross(dp1, dp2), pbr.world_normal));
    let du = (dp2perp * duv1.x + dp1perp * duv2.x) * hand;
    let dv = (dp2perp * duv1.y + dp1perp * duv2.y) * hand;
    let uv1 = uv + fract(params.flow.xy * downhill(params.flow.xy, du, dv) * t) + bend.xy;
    let uv2 = uv + fract(params.flow.zw * downhill(params.flow.zw, du, dv) * t) + bend.zx;
    let n1 = textureSampleGrad(normal_texture, normal_sampler, uv1, duv1, duv2).xy * 2.0 - 1.0;
    let n2 = textureSampleGrad(normal_texture, normal_sampler, uv2, duv1, duv2).xy * 2.0 - 1.0;
    let slope = (n1 * params.bump.x + n2 * params.bump.y) * SLOPE;
    let tn = normalize(vec3(slope / (1.0 + length(slope)), 1.0));
    let N = perturb_normal(pbr.N, dpdx(P), dpdy(P), duv1, duv2, tn);

    let NdotV = max(dot(N, V), 0.0001);
    let fresnel = F0 + (1.0 - F0) * pow(1.0 - NdotV, 5.0);
    // the vertex colour, from the standard material (white base): only its alpha (soft edges) is used
    let vertex = pbr.material.base_color;

    // the scene behind, offset by the normal's tilt where the offset point is still behind the water
    let ndc = frag_coord_to_ndc(in.position);
    let uv_screen = ndc_to_uv(ndc.xy);
    var sample_uv = uv_screen;
@if(DEPTH_PREPASS) {
    let size = vec2<f32>(textureDimensions(depth_prepass_texture));
    let n_view = (view.view_from_world * vec4(N - pbr.world_normal, 0.0)).xy;
    let ruv = clamp(uv_screen + n_view * vec2(1.0, -1.0) * REFRACTION, vec2(0.0), vec2(1.0));
    let d1 = textureLoad(depth_prepass_texture, vec2<i32>(ruv * size), 0);
    if d1 < in.position.z {
        sample_uv = ruv;
    }
}
    let behind = textureSampleLevel(view_transmission_texture, view_transmission_sampler, sample_uv, 0.0).rgb;

    // lighting: reflections only (black diffuse), the scene behind as emissive light (already exposed: alpha 0)
    pbr.N = N;
    pbr.material.base_color = vec4(0.0, 0.0, 0.0, vertex.a);
    pbr.material.emissive = vec4(behind * TINT * (1.0 - fresnel), 0.0);
    pbr.material.metallic = 0.0;
    pbr.material.perceptual_roughness = ROUGHNESS;
    pbr.material.specular_transmission = 0.0;
    pbr.material.diffuse_transmission = 0.0;
    var lit = apply_pbr_lighting(pbr);

@if(DEPTH_PREPASS) {
    if params.ssr.x > 0.5 {
        let R = reflect(-V, N);
        var march = depth_ray_march_new_from_depth(vec2<f32>(textureDimensions(depth_prepass_texture)));
        depth_ray_march_from_cs(&march, position_world_to_ndc(P));
        depth_ray_march_to_ws_dir(&march, R);
        march.linear_steps = 24u;
        march.bisection_steps = 5u;
        march.use_secant = true;
        march.linear_march_exponent = 1.5;
        march.depth_thickness_linear_z = 4.0;
        march.jitter = ign(in.position.xy);
        march.march_behind_surfaces = false;
        let hit = depth_ray_march_march(&march);
        if hit.hit {
            let edge = min(hit.hit_uv, vec2(1.0) - hit.hit_uv);
            let fade = smoothstep(0.0, 0.08, edge.x) * smoothstep(0.0, 0.08, edge.y);
            let F_ab = lighting::F_AB(ROUGHNESS, NdotV);
            let scene = textureSampleLevel(view_transmission_texture, view_transmission_sampler, hit.hit_uv, 0.0).rgb;
            let sky = sky_reflection(P, N, V, ROUGHNESS, in.position);
            lit = vec4(max(lit.rgb + fade * (scene * (F0 * F_ab.x + F_ab.y) - sky), vec3(0.0)), lit.a);
        }
    }
}

    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr, lit);
    return out;
}
