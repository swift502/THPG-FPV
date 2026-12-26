// Path traces indirect light at each covered texel of the lightmap, then denoises it (`render::gi::bake`). The host puts
// lightmap_rt.wgsl or lightmap_bvh.wgsl before it, which have binding 0 and intersect().

// A tile's side without its overlap (`atlas::TILE`).
const TILE = 128u;

// How a surface emits: emission.w (`geometry::emitter`), plus EMITS_LOW for the low strength.
const EMITS_FRONT = 1.0;
const EMITS_BOTH = 2.0;
const EMITS_THROUGH = 3.0;
const EMITS_LOW = 4.0;

// Placed lights: how far they reach. A spot fades over
// its whole cone, so it has no rim.
const LIGHT_RANGE = 40.0;
// The side of a lamp grid cell (`gi::lamps`).
const CELL = 8.0;
// Points on a point light's sphere that a texel looks for, one bit each in `masks`.
const SPHERE_SAMPLES = 32u;
// A ray's length where nothing else limits it.
const FAR = 5000.0;

// Layers of pass-through emitters a ray crosses at most.
const MAX_LAYERS = 8u;

struct Triangle {
    a: vec4f,
    b: vec4f,
    c: vec4f,
}

struct Light {
    position: vec3f,
    // a spot light's vertical direction, 0 for a point light
    axis: f32,
    colour: vec3f,
}

struct Hit {
    distance: f32,
    id: u32,
}

struct Settings {
    to_sun: vec3f,
    rays: u32,
    sun: vec3f,
    sky: f32,
    bounces: u32,
    passes: u32,
    first_tile: u32,
    emissive_strength: f32,
    lights: u32,
    low_emissive_strength: f32,
    // half the cone, radians
    spot_angle: f32,
    // what a surface a metre from a lamp gets
    point_light_strength: f32,
    spot_light_strength: f32,
    // a point light's radius, metres
    light_radius: f32,
    // the triangles rays hit, first in `triangles`
    casters: u32,
}

@group(0) @binding(1) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(2) var<storage, read> samples: array<vec4u>;
@group(0) @binding(3) var<uniform> settings: Settings;
@group(0) @binding(4) var<storage, read_write> radiance: array<vec4f>;
@group(0) @binding(5) var output_pixels: texture_storage_2d<rg32uint, write>;
@group(0) @binding(6) var<storage, read> occupied: array<u32>;
@group(0) @binding(7) var<storage, read> order: array<u32>;
@group(0) @binding(8) var<storage, read_write> filtered: array<vec4f>;
// Mean linear colour, and how it emits.
@group(0) @binding(9) var<storage, read> emission: array<vec4f>;
@group(0) @binding(10) var<storage, read> lights: array<Light>;
@group(0) @binding(11) var<storage, read> grid: array<u32>;
// Each point light's sphere points that aren't inside or behind something, seen from its centre.
@group(0) @binding(12) var<storage, read_write> masks: array<u32>;
// The lamps' direct light per texel, added after denoising.
@group(0) @binding(13) var<storage, read_write> direct: array<vec4f>;
// Each triangle's three corner normals.
@group(0) @binding(14) var<storage, read> corner_normals: array<u32>;

fn random(state: ptr<function, u32>) -> f32 {
    let v = *state * 747796405u + 2891336453u;
    *state = v;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return f32((w >> 22u) ^ w) * (1.0 / 4294967296.0);
}

fn hemisphere(n: vec3f, u: f32, v: f32) -> vec3f {
    let axis = select(vec3f(0,1,0), vec3f(1,0,0), abs(n.y) > 0.9);
    let tangent = normalize(cross(axis, n));
    let phi = 6.28318530718 * v;
    return n * sqrt(1.0-u) + sqrt(u) *
        (cos(phi) * tangent + sin(phi) * cross(n, tangent));
}

fn normal(t: Triangle) -> vec3f {
    return normalize(cross(t.b.xyz-t.a.xyz, t.c.xyz-t.a.xyz));
}

struct Receiver {
    start: vec3f,
    // the shading normal, and the plane paths leave above
    facing: vec3f,
    plane: vec3f,
    seed: u32,
    // the world passes through it, so parts of it may lie inside: a plant's cards reach below the soil
    open: bool,
}

fn receiver(index: u32) -> Receiver {
    let s = samples[index];
    let tri = triangles[s.x];
    let uv = bitcast<vec2f>(s.zw);
    let pos = tri.a.xyz + (tri.b.xyz-tri.a.xyz)*uv.x + (tri.c.xyz-tri.a.xyz)*uv.y;
    let face = normal(tri);
    let corner = 3u*s.x;
    var facing = normalize(unpack4x8snorm(corner_normals[corner]).xyz * (1.0-uv.x-uv.y)
        + unpack4x8snorm(corner_normals[corner+1u]).xyz * uv.x
        + unpack4x8snorm(corner_normals[corner+2u]).xyz * uv.y);
    // Keep boundary samples just inside the receiving face.
    let inward = (tri.a.xyz + tri.b.xyz + tri.c.xyz) / 3.0 - pos;
    let start = pos + inward * min(1.0, 0.003 / max(0.0001, length(inward))) + face*0.002;
    // By position, so faces that meet draw the same rays there: small ones have a texel per corner and nothing to
    // denoise with, and their own noise would show each face.
    let at = bitcast<vec3u>(vec3i(round(pos * 32.0)));
    let seed = at.x * 1664525u ^ at.y * 2246822519u ^ at.z * 3266489917u;
    // nothing rays pass through faces down: a plant's lower normals would look into the void under the soil
    if s.x >= settings.casters {
        facing = normalize(vec3f(facing.x, max(facing.y, 0.0) + 0.001, facing.z));
    }
    // a surface rays pass through may face either way
    let plane = select(facing, face, s.x < settings.casters);
    return Receiver(start, facing, plane, seed, s.x >= settings.casters);
}

fn emits(id: u32) -> f32 {
    return emission[id].w % EMITS_LOW;
}

fn glow(id: u32) -> vec3f {
    let low = emission[id].w > EMITS_LOW;
    return emission[id].rgb * select(settings.emissive_strength, settings.low_emissive_strength, low);
}

// A hardware any-hit query can return a panel behind an opaque blocker.
// Only redo the search in distance order when the first hit is transparent.
fn visible(start: vec3f, dir: vec3f, far: f32) -> bool {
    let first = intersect(start, dir, far, true);
    if first.distance < 0.0 { return true; }
    if emits(first.id) != EMITS_THROUGH { return false; }
    var origin = start;
    var left = far;
    for (var layer = 0u; layer < MAX_LAYERS; layer++) {
        let hit = intersect(origin, dir, left, false);
        if hit.distance < 0.0 { return true; }
        if emits(hit.id) != EMITS_THROUGH { return false; }
        origin += dir * (hit.distance + 0.0005);
        left -= hit.distance + 0.0005;
    }
    return false;
}

// What light `i` sends to a surface if nothing is in the way, in the lightmap's units (radiance off a white one).
fn unshadowed(i: u32, position: vec3f, n: vec3f) -> vec3f {
    let light = lights[i];
    let to = light.position - position;
    let square = dot(to, to);
    if square >= LIGHT_RANGE*LIGHT_RANGE { return vec3f(0); }
    let dir = to * inverseSqrt(max(square, 1e-8));
    let cosine = dot(n, dir);
    if cosine <= 0.0 { return vec3f(0); }
    var cone = 1.0;
    var strength = settings.point_light_strength;
    if light.axis != 0.0 {
        strength = settings.spot_light_strength;
        cone = 1.0 - smoothstep(0.0, settings.spot_angle, acos(clamp(-dir.y * light.axis, -1.0, 1.0)));
    }
    let fade = 1.0 - pow(square / (LIGHT_RANGE*LIGHT_RANGE), 2.0);
    return light.colour * (strength * cone * fade*fade * cosine / max(square, 0.25));
}

// Where `grid` lists the lamps that reach `position`: start and end.
fn nearby(position: vec3f) -> vec2u {
    let origin = vec2f(bitcast<f32>(grid[0]), bitcast<f32>(grid[1]));
    let size = vec2u(grid[2], grid[3]);
    let cell = vec2i(floor((position.xz - origin) / CELL));
    if any(cell < vec2i(0)) || any(cell >= vec2i(size)) { return vec2u(0); }
    let at = 4u + u32(cell.y)*size.x + u32(cell.x);
    return vec2u(grid[at], grid[at + 1u]);
}

fn reaches(start: vec3f, target_: vec3f) -> bool {
    let to = target_ - start;
    let distance = length(to);
    return visible(start, to / distance, distance);
}

// Point `k` of a point light's sphere: a Fibonacci spiral, evenly spread.
fn sphere_point(i: u32, k: u32) -> vec3f {
    let y = 1.0 - 2.0*(f32(k) + 0.5)/f32(SPHERE_SAMPLES);
    let turn = 2.39996323*f32(k);
    let ring = sqrt(1.0 - y*y);
    return lights[i].position + settings.light_radius * vec3f(ring*cos(turn), y, ring*sin(turn));
}

// Once per bake, before the paths: a point near a wall pokes into it, and mustn't count as hidden or shine through.
@compute @workgroup_size(1)
fn lamp_masks(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if i >= settings.lights || lights[i].axis != 0.0 { return; }
    var mask = 0u;
    for (var k = 0u; k < SPHERE_SAMPLES; k++) {
        if reaches(lights[i].position, sphere_point(i, k)) { mask |= 1u << k; }
    }
    masks[i] = mask;
}

// One thread's share of the lamps on a texel itself, without noise: a point light is SPHERE_SAMPLES threads each
// looking for one point of its sphere, a spot light is one thread.
fn lamp_share(lane: u32, position: vec3f, n: vec3f) -> vec3f {
    var total = vec3f(0);
    if lane >= SPHERE_SAMPLES { return total; }
    let range = nearby(position);
    for (var at = range.x; at < range.y; at++) {
        let i = grid[at];
        let light = unshadowed(i, position, n);
        if all(light <= vec3f(0)) { continue; }
        if lights[i].axis != 0.0 {
            if lane == 0u && reaches(position, lights[i].position) { total += light; }
        } else if (masks[i] & (1u << lane)) != 0u && reaches(position, sphere_point(i, lane)) {
            total += light / f32(countOneBits(masks[i]));
        }
    }
    return total;
}

// One light for a bounce, picked in proportion to what it could send, so a vertex costs one shadow ray.
fn one_light(position: vec3f, n: vec3f, state: ptr<function, u32>) -> vec3f {
    var sum = 0.0;
    var picked = 0u;
    var picked_light = vec3f(0);
    let range = nearby(position);
    for (var at = range.x; at < range.y; at++) {
        let i = grid[at];
        let light = unshadowed(i, position, n);
        let weight = light.x + light.y + light.z;
        if weight <= 0.0 { continue; }
        sum += weight;
        if random(state) * sum < weight {
            picked = i;
            picked_light = light;
        }
    }
    if sum <= 0.0 || !reaches(position, lights[picked].position) { return vec3f(0); }
    return picked_light * (sum / (picked_light.x + picked_light.y + picked_light.z));
}

fn path(surface: Receiver, i: u32, offset: f32, state: ptr<function, u32>) -> vec4f {
    var total = vec4f(0);
    var origin = surface.start;
    var dir = hemisphere(surface.facing, (f32(i)+random(state))/f32(settings.rays),
                         fract(offset + f32(i)*0.618033989));
    var weight = vec3f(1);
    // a smooth normal's hemisphere dips below its face: those rays leave mirrored, not into the surface itself
    let below = dot(dir, surface.plane);
    if below < 0.0 { dir -= 2.0*below*surface.plane; }
    for (var depth = 0u; depth <= settings.bounces; depth++) {
        var hit = intersect(origin, dir, FAR, false);
        // Additive cards contribute without consuming a bounce or sealing a gap. A buried point sees out through
        // the back of what covers it, or it bakes black and bleeds up the card.
        for (var layer = 0u; layer < MAX_LAYERS; layer++) {
            if hit.distance < 0.0 { break; }
            let through = emits(hit.id) == EMITS_THROUGH;
            if !through && !(depth == 0u && surface.open && dot(normal(triangles[hit.id]), dir) >= 0.0) { break; }
            if through { total += vec4f(weight * glow(hit.id), 0.0); }
            origin += dir * (hit.distance + 0.0005);
            hit = intersect(origin, dir, FAR, false);
        }
        if hit.distance < 0.0 {
            // A hole under the map is not a light source.
            if dir.y >= 0.0 {
                let colour = mix(vec3f(1.0,1.0,1.05), vec3f(0.6,0.8,1.2), sqrt(dir.y));
                total += vec4f(weight * colour * settings.sky, select(0.0,1.0,depth==0u));
            }
            break;
        }
        let t = triangles[hit.id];
        let n = normal(t);
        let mode = emits(hit.id);
        let front = dot(n,dir) < 0.0;
        // Incoming radiance is emitted before any reflection at this surface,
        // even at the last hit. Back faces still block the path.
        if mode == EMITS_BOTH || (front && mode == EMITS_FRONT) {
            total += vec4f(weight * glow(hit.id), 0.0);
        }
        if !front || depth == settings.bounces { break; }
        origin += dir * hit.distance + n*0.002;
        weight *= vec3f(t.a.w,t.b.w,t.c.w);
        let cosine = dot(n,settings.to_sun);
        if cosine>0.0 && settings.to_sun.y>0.0 {
            if visible(origin, settings.to_sun, FAR) {
                total += vec4f(weight*settings.sun*cosine,0.0);
            }
        }
        total += vec4f(weight*one_light(origin, n, state), 0.0);
        dir = hemisphere(n,random(state),random(state));
    }
    return total;
}

var<workgroup> partial: array<vec4f, 64>;

// One workgroup per covered texel. Every texel gets the full preset sample count.
@compute @workgroup_size(64)
fn trace(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let index = occupied[group.x];
    let surface = receiver(index);
    var state = surface.seed;
    let offset = random(&state);
    state ^= lane * 0x9e3779b9u;
    var total = vec4f(0);
    for (var j = lane; j < settings.rays; j += 64u) {
        total += path(surface, order[j], offset, &state);
    }
    partial[lane] = total;
    for (var step = 32u; step > 0u; step >>= 1u) {
        workgroupBarrier();
        if lane < step { partial[lane] += partial[lane+step]; }
    }
    if lane == 0u { radiance[index] = partial[0] / f32(settings.rays); }
    if settings.lights == 0u { return; }
    workgroupBarrier();
    partial[lane] = vec4f(lamp_share(lane, surface.start, surface.facing), 0.0);
    for (var step = 32u; step > 0u; step >>= 1u) {
        workgroupBarrier();
        if lane < step { partial[lane] += partial[lane+step]; }
    }
    if lane == 0u { direct[index] = partial[0]; }
}

// the chart id's bit for a smooth-shaded chart
const SMOOTH: u32 = 0x80000000u;

fn filter_texel(center: u32, pitch: u32) -> vec4f {
    let chart = samples[center].y;
    var sum = vec4f(0);
    var count = 0.0;
    for (var y=-1; y<=1; y++) {
        for (var x=-1; x<=1; x++) {
            let j = u32(i32(center)+x+y*i32(pitch));
            if samples[j].y != chart { continue; }
            // A smooth-shaded chart is mostly gradient across a few texels: taking only opposite pairs keeps it.
            if (chart & SMOOTH) != 0u && samples[2u*center-j].y != chart { continue; }
            // Reject abrupt changes in sky visibility, e.g. a floor passing
            // under a partition within the same chart.
            if abs(radiance[center].a-radiance[j].a)>0.375 { continue; }
            let w = f32((2-abs(x))*(2-abs(y)));
            sum += w*radiance[j];
            count += w;
        }
    }
    return sum/count;
}

// Filter the overlap too. Each step consumes one ring of valid neighbours.
@compute @workgroup_size(64)
fn denoise_intermediate(@builtin(global_invocation_id) gid: vec3u) {
    let pitch = TILE + 2u*settings.passes;
    let x = gid.x % pitch;
    let y = gid.x / pitch;
    if x == 0u || y == 0u || x >= pitch-1u || y >= pitch-1u { return; }
    let center = gid.y*pitch*pitch + gid.x;
    if samples[center].y != 0u {
        filtered[center] = filter_texel(center, pitch);
    }
}

// The last pass writes the tile, without its overlap, to the atlas. The placed lights' direct light joins here: it has
// no noise, and filtering would blur its shadows and cones.
@compute @workgroup_size(64)
fn denoise(@builtin(global_invocation_id) gid: vec3u) {
    let tile = gid.x / (TILE*TILE);
    let pixel = gid.x % (TILE*TILE);
    let halo = settings.passes;
    let pitch = TILE + 2u*halo;
    let center = tile*pitch*pitch + (pixel/TILE+halo)*pitch + pixel%TILE+halo;
    if samples[center].y == 0u { return; }
    let columns = textureDimensions(output_pixels).x / TILE;
    let id = settings.first_tile + tile;
    let coords = vec2u(id%columns, id/columns)*TILE + vec2u(pixel%TILE, pixel/TILE);
    var lamps = vec4f(0);
    if settings.lights != 0u { lamps = direct[center]; }
    let value = min(filter_texel(center, pitch) + lamps, vec4f(65504.0));
    // Preserve the same binary16 rounding as the cache and Bevy texture.
    textureStore(output_pixels, coords, vec4u(pack2x16float(value.xy), pack2x16float(value.zw), 0u, 0u));
}
