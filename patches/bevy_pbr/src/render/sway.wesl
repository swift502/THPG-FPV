// THPG patch: a breeze through foliage, flags and banners. A vertex's sway attribute says what it is:
// - foliage (z, w zero): x is how far it may move, in metres. Plants lean downwind in slow gusts that roll across the
//   map, and their leaves flutter.
// - cloth: (x, y) is how far it moves along the sheet's horizontal normal (its x, z), and (z, w) the wave running
//   over the sheet, in radians per metre along its horizontal axis and upwards. Longer waves flap slower.
// - hanging banner (w = SWING): (x, y) as for cloth, z how far down the sheet the vertex is, 0 to 1. The wind pushes
//   it to and fro as one piece, and a little sideways, its bottom trailing.
// A function of the vertex, its mesh's transform and tag and the time alone, so every pass agrees. A mesh tagged 1
// stands still (`world::wind`).

const WIND: vec2<f32> = vec2<f32>(0.8, 0.6);
// radians a second per radian a metre of a cloth's wave, and the most
const FLAP: f32 = 4.5;
const MAX_FLAP: f32 = 9.0;
const SWING: f32 = 100.0;

struct Sway {
    // to add to the world position
    offset: vec3<f32>,
    // the surface's tilt, for `sway_normal`
    axis: vec3<f32>,
    slope: vec3<f32>,
}

fn gust(p: vec3<f32>, t: f32) -> f32 {
    let along = dot(p.xz, WIND);
    let across = dot(p.xz, vec2<f32>(-WIND.y, WIND.x));
    return 0.65 + 0.35 * sin(along * 0.11 - t * 0.84 + sin(across * 0.07 + t * 0.156));
}

fn sway(p: vec3<f32>, data: vec4<f32>, world_from_local: mat4x4<f32>, t: f32, tag: u32) -> Sway {
    var out = Sway(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
    let amount = length(data.xy);
    if tag != 0u || (data.x == 0.0 && data.y == 0.0) {
        return out;
    }
    if data.z == 0.0 && data.w == 0.0 {
        let along = dot(p.xz, WIND);
        let across = dot(p.xz, vec2<f32>(-WIND.y, WIND.x));
        let lean = 0.35 + 0.5 * sin(t * 2.04 - along * 0.35 + across * 0.2) + 0.15 * sin(t * 3.48 - along * 0.6);
        let flutter = sin(vec3<f32>(t * 6.12, t * 7.56, t * 5.28) + p.yzx * 3.7 + p.zxy * 1.9);
        out.offset = data.x * gust(p, t) * (vec3<f32>(WIND.x, 0.0, WIND.y) * lean + 0.15 * flutter);
        return out;
    }
    // placed props turn their sheets
    let n = normalize((world_from_local * vec4<f32>(data.x, 0.0, data.y, 0.0)).xyz);
    if data.w == SWING {
        // leaning downwind, rocking; each banner at its own time
        let at = dot(p.xz, vec2<f32>(0.37, 0.53));
        let push = 0.5 * dot(n.xz, WIND) + 0.5 * sin(t * 3.0 + at - data.z * 0.9)
            + 0.2 * sin(t * 4.6 + at * 1.7 - data.z * 1.6);
        // within its own plane, out of step with the push
        let h = vec3<f32>(-n.z, 0.0, n.x);
        let side = 0.1 * dot(h.xz, WIND) + 0.25 * sin(t * 2.2 + at * 1.3 - data.z * 0.7);
        out.offset = amount * gust(p, t) * (n * push + h * side);
        return out;
    }
    let wave = data.z * vec3<f32>(-n.z, 0.0, n.x) + vec3<f32>(0.0, data.w, 0.0);
    let phase = dot(p, wave) - min(FLAP * length(data.zw), MAX_FLAP) * t;
    let reach = amount * gust(p, t);
    out.offset = reach * (n * (sin(phase) + 0.35 * sin(1.7 * phase + 1.3))
        + vec3<f32>(0.0, 0.15 * sin(0.8 * phase + 2.0), 0.0));
    out.axis = n;
    out.slope = reach * (cos(phase) + 0.6 * cos(1.7 * phase + 1.3)) * wave;
    return out;
}

// The normal of the rippled surface, so the light follows the folds.
fn sway_normal(normal: vec3<f32>, s: Sway) -> vec3<f32> {
    return normalize(normal - dot(normal, s.axis) * s.slope);
}
