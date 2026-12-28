// The water jets' particles (render/particles.rs). A particle's index picks its slot in the emitter's cycle; each
// time round it draws new random numbers. All of its state follows from its age.
//
// Spray is lit like a white surface of the scene: by the sky (the atmosphere's environment map) and by the sun, dimmed
// by the atmosphere and its shadows.

import bevy_pbr::render::{
    mesh_functions,
    mesh_view_bindings::{globals, lights, view},
    shadows::fetch_directional_shadow,
    view_transformations::position_world_to_clip,
};
@if(ENVIRONMENT_MAP)
import bevy_pbr::render::mesh_view_bindings as bindings;
@if(ENVIRONMENT_MAP)
import bevy_render::maths::quat_rotate;
@if(ATMOSPHERE)
import bevy_pbr::atmosphere::{bruneton_functions, functions};
@if(ATMOSPHERE)
import bevy_pbr::render::mesh_view_bindings::{
    atmosphere, atmosphere_transmittance_sampler, atmosphere_transmittance_texture,
};

struct Params {
    // direction, half the cone's angle (radians)
    direction: vec4<f32>,
    // start box, particles per second
    area: vec4<f32>,
    // speed from, to; life from, to
    motion: vec4<f32>,
    // gravity, upright column (1) or facing the camera (0)
    gravity: vec4<f32>,
    // width and height at birth, at death
    size: vec4<f32>,
    // colour key times, particle count
    times: vec4<f32>,
    // spin from, to; phase of the emitter
    spin: vec4<f32>,
    colours: array<vec4<f32>, 4>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> params: Params;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var particle_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var particle_sampler: sampler;

// share of the sun's illuminance a droplet sends to the eye: a white surface facing it sends 1 / π
const SUN: f32 = 0.2;
// share of the game's alpha: its sprites stack many deep, and blended in linear light they read far denser than there
const OPACITY: f32 = 0.2;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    // corner (xy), particle index (z)
    @location(0) position: vec3<f32>,
}

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
    @location(2) world: vec3<f32>,
}

fn hash(n: u32) -> f32 {
    var x = n * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    return f32((x >> 22u) ^ x) / 4294967295.0;
}

fn colour_at(u: f32) -> vec4<f32> {
    let t = params.times.xyz;
    if u < t.x {
        return mix(params.colours[0], params.colours[1], u / max(t.x, 0.001));
    }
    if u < t.y {
        return mix(params.colours[1], params.colours[2], (u - t.x) / max(t.y - t.x, 0.001));
    }
    return mix(params.colours[2], params.colours[3], saturate((u - t.y) / max(t.z - t.y, 0.001)));
}

@vertex
fn vertex(in: Vertex) -> Varying {
    var out: Varying;
    let index = u32(in.position.z);
    let count = params.times.w;
    let period = count / params.area.w;
    let turn = globals.time / period + in.position.z / count + params.spin.z;
    let age = fract(turn) * period;
    let seed = (index + u32(floor(turn)) * 4099u) * 11u;
    let life = mix(params.motion.z, params.motion.w, hash(seed));
    if age >= life {
        // dead: a point behind the near plane
        out.position = vec4(0.0, 0.0, -1.0, 1.0);
        return out;
    }
    let u = age / life;

    let dir = params.direction.xyz;
    let side = normalize(cross(dir, select(vec3(1.0, 0.0, 0.0), vec3(0.0, 0.0, 1.0), abs(dir.x) > 0.9)));
    let cos_angle = mix(1.0, cos(params.direction.w), hash(seed + 1u));
    let sin_angle = sqrt(max(1.0 - cos_angle * cos_angle, 0.0));
    let around = 6.2831853 * hash(seed + 2u);
    let ray = dir * cos_angle + (side * cos(around) + cross(dir, side) * sin(around)) * sin_angle;
    let speed = mix(params.motion.x, params.motion.y, hash(seed + 3u));
    let start = params.area.xyz * (vec3(hash(seed + 4u), hash(seed + 5u), hash(seed + 6u)) - 0.5);
    let local = start + ray * speed * age + 0.5 * params.gravity.xyz * age * age;
    let world_from_local = mesh_functions::get_world_from_local(in.instance_index);
    let centre = mesh_functions::mesh_position_local_to_world(world_from_local, vec4(local, 1.0)).xyz;

    let size = mix(params.size.xy, params.size.zw, u);
    var corner = in.position.xy * size;
    var right = view.world_from_view[0].xyz;
    var up = view.world_from_view[1].xyz;
    if params.gravity.w > 0.5 {
        up = vec3(0.0, 1.0, 0.0);
        let across = cross(up, view.world_position - centre);
        right = across / max(length(across), 0.001);
    } else {
        let angle = mix(params.spin.x, params.spin.y, hash(seed + 7u)) * age;
        corner = vec2(corner.x * cos(angle) - corner.y * sin(angle), corner.x * sin(angle) + corner.y * cos(angle));
    }
    let world = centre + right * corner.x + up * corner.y;
    out.world = world;
    out.position = position_world_to_clip(world);
    out.uv = vec2(in.position.x + 0.5, 0.5 - in.position.y);
    out.colour = colour_at(u);
    return out;
}

// What a white surface facing `direction` gets from the sky.
fn sky(direction: vec3<f32>) -> vec3<f32> {
    var light = vec3(0.0);
    @if(ENVIRONMENT_MAP) {
        var ray = quat_rotate(bindings::light_probes.view_rotation, direction);
        // cube maps are left-handed
        ray.z = -ray.z;
        @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
        if bindings::light_probes.view_cubemap_index >= 0 {
            light = textureSampleLevel(
                bindings::diffuse_environment_maps[bindings::light_probes.view_cubemap_index],
                bindings::environment_map_sampler, ray, 0.0).rgb;
        }
        @if(!MULTIPLE_LIGHT_PROBES_IN_ARRAY)
        {
            light = textureSampleLevel(bindings::diffuse_environment_map, bindings::environment_map_sampler, ray, 0.0).rgb;
        }
        light *= bindings::light_probes.intensity_for_view;
    }
    return light;
}

// The share of the sun's light that gets through the atmosphere to `world`.
fn through_air(world: vec3<f32>, to_sun: vec3<f32>, angular_size: f32) -> vec3<f32> {
    var share = vec3(1.0);
    @if(ATMOSPHERE) {
        let at = functions::clamp_to_surface(atmosphere, (atmosphere.world_to_atmosphere * vec4(world, 1.0)).xyz);
        let r = length(at);
        let mu = dot(to_sun, at / r);
        let uv = bruneton_functions::transmittance_lut_r_mu_to_uv(atmosphere, r, mu);
        share = textureSampleLevel(atmosphere_transmittance_texture, atmosphere_transmittance_sampler, uv, 0.0).rgb
            * functions::calculate_visible_sun_ratio(atmosphere, r, mu, angular_size);
    }
    return share;
}

@fragment
fn fragment(in: Varying) -> @location(0) vec4<f32> {
    let colour = textureSample(particle_texture, particle_sampler, in.uv) * in.colour;
    // lit from above and from the eye's side alike, as a volume is
    let towards = view.world_position - in.world;
    let side = normalize(vec3(towards.x, 0.001, towards.z));
    var light = 0.5 * (sky(vec3(0.0, 1.0, 0.0)) + sky(side));
    if lights.n_directional_lights > 0u {
        let sun = lights.directional_lights[0];
        let view_z = dot(vec4(
            view.view_from_world[0].z,
            view.view_from_world[1].z,
            view.view_from_world[2].z,
            view.view_from_world[3].z,
        ), vec4(in.world, 1.0));
        let lit = fetch_directional_shadow(0u, vec4(in.world, 1.0), sun.direction_to_light, view_z, in.position.xy);
        light += sun.color.rgb * through_air(in.world, sun.direction_to_light, sun.sun_disk_angular_size) * SUN * lit;
    }
    return vec4(colour.rgb * light * view.exposure, colour.a * OPACITY);
}
