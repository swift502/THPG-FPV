// Path traces indirect light at each covered texel of the lightmap, then denoises it (`render::gi::bake`). The host puts
// lightmap_rt.wgsl or lightmap_bvh.wgsl before it, which have binding 0 and intersect().

// A tile's side without its overlap (`atlas::TILE`).
const TILE = 128u;

// How a surface emits: emission.w (`geometry::emitter`).
const EMITS_FRONT = 1.0;
const EMITS_BOTH = 2.0;
const EMITS_THROUGH = 3.0;

// Layers of pass-through emitters a ray crosses at most.
const MAX_LAYERS = 8u;

struct Triangle {
    a: vec4f,
    b: vec4f,
    c: vec4f,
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
    facing: vec3f,
    seed: u32,
}

fn receiver(index: u32) -> Receiver {
    let s = samples[index];
    let tri = triangles[s.x];
    let uv = bitcast<vec2f>(s.zw);
    let pos = tri.a.xyz + (tri.b.xyz-tri.a.xyz)*uv.x + (tri.c.xyz-tri.a.xyz)*uv.y;
    let facing = normal(tri);
    // Keep boundary samples just inside the receiving face.
    let inward = (tri.a.xyz + tri.b.xyz + tri.c.xyz) / 3.0 - pos;
    let start = pos + inward * min(1.0, 0.003 / max(0.0001, length(inward))) + facing*0.002;
    let seed = s.x ^ (s.z * 1664525u) ^ (s.w * 2246822519u);
    return Receiver(start, facing, seed);
}

// A hardware any-hit query can return a panel behind an opaque blocker.
// Only redo the search in distance order when the first hit is transparent.
fn sun_visible(start: vec3f) -> bool {
    let first = intersect(start, settings.to_sun, true);
    if first.distance < 0.0 { return true; }
    if emission[first.id].w != EMITS_THROUGH { return false; }
    var origin = start;
    for (var layer = 0u; layer < MAX_LAYERS; layer++) {
        let hit = intersect(origin, settings.to_sun, false);
        if hit.distance < 0.0 { return true; }
        if emission[hit.id].w != EMITS_THROUGH { return false; }
        origin += settings.to_sun * (hit.distance + 0.0005);
    }
    return false;
}

fn path(surface: Receiver, i: u32, offset: f32, state: ptr<function, u32>) -> vec4f {
    var total = vec4f(0);
    var origin = surface.start;
    var dir = hemisphere(surface.facing, (f32(i)+random(state))/f32(settings.rays),
                         fract(offset + f32(i)*0.618033989));
    var weight = vec3f(1);
    for (var depth = 0u; depth <= settings.bounces; depth++) {
        var hit = intersect(origin, dir, false);
        // Additive cards contribute without consuming a bounce or sealing a gap.
        for (var layer = 0u; layer < MAX_LAYERS; layer++) {
            if hit.distance < 0.0 || emission[hit.id].w != EMITS_THROUGH { break; }
            total += vec4f(weight * emission[hit.id].rgb * settings.emissive_strength, 0.0);
            origin += dir * (hit.distance + 0.0005);
            hit = intersect(origin, dir, false);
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
        let light = emission[hit.id];
        let front = dot(n,dir) < 0.0;
        // Incoming radiance is emitted before any reflection at this surface,
        // even at the last hit. Back faces still block the path.
        if light.w == EMITS_BOTH || (front && light.w == EMITS_FRONT) {
            total += vec4f(weight * light.rgb * settings.emissive_strength, 0.0);
        }
        if !front || depth == settings.bounces { break; }
        origin += dir * hit.distance + n*0.002;
        weight *= vec3f(t.a.w,t.b.w,t.c.w);
        let cosine = dot(n,settings.to_sun);
        if cosine>0.0 && settings.to_sun.y>0.0 {
            if sun_visible(origin) {
                total += vec4f(weight*settings.sun*cosine,0.0);
            }
        }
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
}

fn filter_texel(center: u32, pitch: u32) -> vec4f {
    let chart = samples[center].y;
    var sum = vec4f(0);
    var count = 0.0;
    for (var y=-1; y<=1; y++) {
        for (var x=-1; x<=1; x++) {
            let j = u32(i32(center)+x+y*i32(pitch));
            if samples[j].y != chart { continue; }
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

// The last pass writes the tile, without its overlap, to the atlas.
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
    let value = min(filter_texel(center, pitch),vec4f(65504.0));
    // Preserve the same binary16 rounding as the cache and Bevy texture.
    textureStore(output_pixels, coords, vec4u(pack2x16float(value.xy), pack2x16float(value.zw), 0u, 0u));
}
