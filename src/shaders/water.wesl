// Still water (water.rs). Per pixel:
//   waves: octaves of gradient noise drifting with the flow, each faded out once smaller than the pixel; the slope
//     variance it loses becomes roughness, so distant water turns from rippled to a broad glossy sheen;
//   Fresnel: Schlick with water's F0 (0.02);
//   below the surface: the scene behind the water (the opaque pass's colour), offset by the waves and dimmed per
//     colour by the light's path through the water, down to the bed and up to the eye (the depth prepass); the
//     water's own colour (light it scatters back) takes over with depth, so shallows show the bed and deep water is
//     dark green;
//   reflection: Bevy's lighting gives the sky reflection and the sun's glints and shadows; screen-space reflections
//     (a depth-buffer ray march, Bevy's) replace the sky wherever the reflected ray hits the scene; only at High
//     water quality (flow.w);
//   puddles are clear (no extinction or colour, only a faint tint) and in the lightmap: under a roof its light is
//     reflected instead of the sky.

import bevy_pbr::{
    render::{
        forward_io::{VertexOutput, FragmentOutput},
        pbr_fragment::pbr_input_from_standard_material,
        pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
        mesh_view_bindings::{view, globals, view_transmission_texture, view_transmission_sampler},
        view_transformations::{position_world_to_ndc, position_ndc_to_world, uv_to_ndc},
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
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;

struct WaterParams {
    // extinction per metre (rgb), refraction strength
    extinction: vec4<f32>,
    // scattered colour (rgb), wave slope per octave
    scatter: vec4<f32>,
    // flow direction (xz), flow speed (m/s), screen-space reflections on (1) / off (0)
    flow: vec4<f32>,
    // tint of the scene behind (rgb), whatever the depth
    tint: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> water: WaterParams;

const F0: f32 = 0.02;
// baked sky visibility from which the whole sky reflects: only enclosed water loses it
const OPEN_SKY: f32 = 0.6;

// pcg2d: a gradient per integer lattice point, exact at any distance from the origin
fn gradient(p: vec2<f32>) -> vec2<f32> {
    var q = bitcast<vec2<u32>>(vec2<i32>(p));
    q = q * 1664525u + 1013904223u;
    q.x += q.y * 1664525u;
    q.y += q.x * 1664525u;
    q = q ^ (q >> vec2<u32>(16u));
    q.x += q.y * 1664525u;
    q.y += q.x * 1664525u;
    q = q ^ (q >> vec2<u32>(16u));
    return vec2<f32>(q) * (2.0 / 4294967295.0) - 1.0;
}

// Gradient noise and its derivatives (Inigo Quilez): (value, d/dx, d/dy).
fn noised(p: vec2<f32>) -> vec3<f32> {
    let i = floor(p);
    let f = p - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let ga = gradient(i);
    let gb = gradient(i + vec2(1.0, 0.0));
    let gc = gradient(i + vec2(0.0, 1.0));
    let gd = gradient(i + vec2(1.0, 1.0));
    let va = dot(ga, f);
    let vb = dot(gb, f - vec2(1.0, 0.0));
    let vc = dot(gc, f - vec2(0.0, 1.0));
    let vd = dot(gd, f - vec2(1.0, 1.0));
    let v = va + u.x * (vb - va) + u.y * (vc - va) + u.x * u.y * (va - vb - vc + vd);
    let d = ga + u.x * (gb - ga) + u.y * (gc - ga) + u.x * u.y * (ga - gb - gc + gd)
        + du * (u.yx * (va - vb - vc + vd) + vec2(vb, vc) - va);
    return vec3(v, d);
}

// The water surface's slope (dh/dx, dh/dz) at world xz. `footprint` is a pixel's size in metres; octaves smaller
// than about two pixels fade out, their slope variance added to `lost`.
fn wave_slope(xz: vec2<f32>, t: f32, footprint: f32, lost: ptr<function, f32>) -> vec2<f32> {
    let flow = water.flow.xy * water.flow.z;
    var slope = vec2(0.0);
    var wavelength = 7.0;
    var amplitude = water.scatter.w;
    for (var o = 0u; o < 6u; o++) {
        // each octave turned and travelling its own way, all carried by the flow
        let a = f32(o) * 2.39996;
        let rot = mat2x2<f32>(cos(a), sin(a), -sin(a), cos(a));
        let speed = 0.5 * sqrt(wavelength);
        let p = rot * (xz - flow * t) / wavelength + vec2(speed * t / wavelength, 0.0);
        let n = noised(p);
        let fade = 1.0 - smoothstep(0.25, 0.6, footprint / wavelength);
        slope += (transpose(rot) * n.yz) * amplitude * fade;
        *lost += amplitude * amplitude * 0.5 * (1.0 - fade * fade);
        wavelength *= 0.47;
        amplitude *= 0.82;
    }
    return slope;
}

// Interleaved gradient noise: ray-march jitter without a texture
fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

// What Bevy's lighting added as the sky's reflection (the environment map), so screen-space hits can stand in for it.
// `sky`: how much of the sky is seen; `bounce`: the lightmap's light, reflected instead of the rest.
fn sky_reflection(P: vec3<f32>, N: vec3<f32>, V: vec3<f32>, perceptual_roughness: f32, sky: f32, bounce: vec3<f32>) -> vec3<f32> {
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
    // The camera's cubemap is the only reflection probe.
    var ranges: clustered_forward::ClusterableObjectIndexRanges;
    let env = environment_map::environment_map_light(&input, &ranges, true);
    out = (env.specular * sky + bounce * F0 * (1.0 - sky)) * view.exposure;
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
    var sky_visibility = 1.0;
    var bounce = vec3(0.0);
@if(MAP_LIGHTMAP) {
    // below 0: not in the lightmap
    if pbr.map_sky >= 0.0 {
        pbr.map_sky = smoothstep(0.0, OPEN_SKY, pbr.map_sky);
        sky_visibility = pbr.map_sky;
        bounce = pbr.lightmap_light;
    }
}

    // waves
    let footprint = max(length(dpdx(P.xz)), length(dpdy(P.xz)));
    var lost = 0.0;
    let slope = wave_slope(P.xz, globals.time, footprint, &lost);
    let up = normalize(in.world_normal);
    let N = normalize(up - vec3(slope.x, 0.0, slope.y));
    // GGX roughness from the unresolved waves' slope variance (alpha^2 ~ 2 variance)
    let alpha = sqrt(0.0025 + 2.0 * lost);
    let perceptual_roughness = clamp(sqrt(alpha), 0.08, 0.45);
    let NdotV = max(dot(N, V), 0.0001);
    let fresnel = F0 + (1.0 - F0) * pow(1.0 - NdotV, 5.0);

    // below the surface
    // DLSS renders into the top left of full-size depth and transmission textures.
    let size = view.main_pass_viewport.zw;
    let scene_scale = size / view.viewport.zw;
    let uv = in.position.xy / size;
    var bed = vec3(0.0);
    var transmittance = vec3(0.0);
    var sample_uv = uv;
@if(DEPTH_PREPASS) {
    let d0 = textureLoad(depth_prepass_texture, vec2<i32>(in.position.xy), 0);
    let bed0 = position_ndc_to_world(vec3(uv_to_ndc(uv), d0));
    // offset by the waves' slope seen from the camera, stronger where the water is deeper (up to a metre)
    let depth_below = select(10.0, max(P.y - bed0.y, 0.0), d0 > 0.0);
    let n_view = (view.view_from_world * vec4(N - up, 0.0)).xy;
    let ruv = uv + n_view * vec2(1.0, -1.0) * water.extinction.w * saturate(depth_below);
    let d1 = textureLoad(depth_prepass_texture, vec2<i32>(clamp(ruv, vec2(0.0), vec2(1.0)) * size), 0);
    // the refracted point must still be behind the water (reverse z: smaller is farther)
    var d = d0;
    if d1 < in.position.z {
        sample_uv = clamp(ruv, vec2(0.0), vec2(1.0));
        d = d1;
    }
    // the path from the bed up to the eye, plus the light's way down to the bed (the scene behind was lit dry)
    let floor = position_ndc_to_world(vec3(uv_to_ndc(sample_uv), d));
    let path = select(1.0e4, distance(floor, P) + max(P.y - floor.y, 0.0) * 1.5, d > 0.0);
    transmittance = exp(-water.extinction.rgb * path);
    bed = textureSampleLevel(view_transmission_texture, view_transmission_sampler, sample_uv * scene_scale, 0.0).rgb;
}

    // lighting: the scattered light as a diffuse colour, the bed as emissive light (already exposed: alpha 0)
    pbr.N = N;
    pbr.material.base_color = vec4(water.scatter.rgb * (1.0 - transmittance), 1.0);
    pbr.material.metallic = 0.0;
    pbr.material.perceptual_roughness = perceptual_roughness;
    pbr.material.specular_transmission = 0.0;
    pbr.material.diffuse_transmission = 0.0;
    pbr.material.emissive = vec4(bed * water.tint.rgb * transmittance * (1.0 - fresnel), 0.0);
    var colour = apply_pbr_lighting(pbr);

    // screen-space reflections replace the sky's where the reflected ray meets the scene
@if(DEPTH_PREPASS) {
    if water.flow.w > 0.5 {
        let R = reflect(-V, N);
        var march = depth_ray_march_new_from_depth(size);
        depth_ray_march_from_cs(&march, position_world_to_ndc(P));
        depth_ray_march_to_ws_dir(&march, R);
        march.linear_steps = 32u;
        march.bisection_steps = 6u;
        march.use_secant = true;
        march.linear_march_exponent = 1.5;
        march.depth_thickness_linear_z = 4.0;
        march.jitter = ign(in.position.xy);
        march.march_behind_surfaces = false;
        let hit = depth_ray_march_march(&march);
        if hit.hit {
            let edge = min(hit.hit_uv, vec2(1.0) - hit.hit_uv);
            let fade = smoothstep(0.0, 0.08, edge.x) * smoothstep(0.0, 0.08, edge.y)
                * (1.0 - smoothstep(0.35, 0.45, perceptual_roughness));
            let F_ab = lighting::F_AB(perceptual_roughness, NdotV);
            let scene = textureSampleLevel(view_transmission_texture, view_transmission_sampler, hit.hit_uv * scene_scale, 0.0).rgb;
            let sky = sky_reflection(P, N, V, perceptual_roughness, sky_visibility, bounce);
            colour = vec4(max(colour.rgb + fade * (scene * (F0 * F_ab.x + F_ab.y) - sky), vec3(0.0)), colour.a);
        }
    }
}

    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr, colour);
    return out;
}
