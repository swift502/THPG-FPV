// Digital FPV video feed, as seen in the goggles: the encoder smears fine detail (mostly
// horizontally), the camera over-sharpens it back with wide halos, the colour channels split
// towards the edges, and there's sensor grain, muted colour and a rounded goggle vignette.
// Runs after tonemapping; sizes are in pixels at 1080p and scale with the resolution.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Dvr {
    time: f32,
}

@group(0) @binding(0) var screen: texture_2d<f32>;
@group(0) @binding(1) var screen_sampler: sampler;
@group(0) @binding(2) var<uniform> dvr: Dvr;

/// Horizontal smear of the encoder, px.
const SMEAR: f32 = 1.5;
/// Radius and amount of the over-sharpening.
const SHARPEN_RADIUS: f32 = 2.5;
const SHARPEN: f32 = 1.6;
/// Red / blue split: sideways everywhere, plus radially towards the edges, px.
const SPLIT_CENTRE: f32 = 0.8;
const SPLIT_EDGE: f32 = 3.0;
const SATURATION: f32 = 0.8;
const CONTRAST: f32 = 1.05;
/// Grain strength, cell size (px) and refresh rate (per second).
const GRAIN: f32 = 0.035;
const GRAIN_SIZE: f32 = 1.5;
const GRAIN_RATE: f32 = 30.0;
/// Radius of the round goggle cutout, as a fraction of the half-diagonal, and where it's fully black.
const VIGNETTE: f32 = 0.89;
const VIGNETTE_EDGE: f32 = 0.9;

/// The OSD crosshair, drawn into the feed so it gets the same treatment: `data/crosshair.png`
/// as bit rows (bit x = column x), one OSD cell per bit; a cell is 4.1 px at 1440p.
const OSD_SIZE: vec2<i32> = vec2(20, 14);
const OSD_CELL: f32 = 4.1 / 1440.0;
var<private> OSD_WHITE: array<u32, 14> = array<u32, 14>(0x00000, 0x00600, 0x00000, 0x00000, 0x00600, 0x00900, 0x49092, 0x49092, 0x00900, 0x00600, 0x00000, 0x00000, 0x00600, 0x00000);
var<private> OSD_BLACK: array<u32, 14> = array<u32, 14>(0x00600, 0x00000, 0x00000, 0x00600, 0x00900, 0x01680, 0x92949, 0x92949, 0x01680, 0x00900, 0x00600, 0x00000, 0x00000, 0x00600);

/// The crosshair over `c` (gamma space) at `uv`.
fn osd(c: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(screen));
    let cell = vec2<i32>(floor((uv - 0.5) * size / (OSD_CELL * size.y))) + OSD_SIZE / 2;
    if any(cell < vec2(0)) || any(cell >= OSD_SIZE) {
        return c;
    }
    let bit = 1u << u32(cell.x);
    if (OSD_WHITE[cell.y] & bit) != 0u {
        return vec3(1.0);
    }
    if (OSD_BLACK[cell.y] & bit) != 0u {
        return vec3(0.0);
    }
    return c;
}

fn fetch(uv: vec2<f32>) -> vec3<f32> {
    let c = textureSampleLevel(screen, screen_sampler, uv, 0.0).rgb;
    return osd(pow(max(c, vec3(0.0)), vec3(1.0 / 2.2)), uv);
}

/// The encoder's softness: a short horizontal smear.
fn soft(uv: vec2<f32>, px: vec2<f32>) -> vec3<f32> {
    let d = vec2(px.x * SMEAR, 0.0);
    return fetch(uv) * 0.4 + (fetch(uv + d) + fetch(uv - d)) * 0.3;
}

/// Soft, then sharpened against a wider ring blur (unsharp mask), which gives the halos.
fn feed(uv: vec2<f32>, px: vec2<f32>) -> vec3<f32> {
    let s = soft(uv, px);
    var blur = vec3(0.0);
    for (var i = 0; i < 8; i++) {
        let a = f32(i) * 0.7853982;
        blur += fetch(uv + vec2(cos(a) * 1.5, sin(a)) * SHARPEN_RADIUS * px);
    }
    return s + SHARPEN * (s - blur / 8.0);
}

fn hash(p: vec3<f32>) -> f32 {
    var q = fract(p * vec3(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yxz + 33.33);
    return fract((q.x + q.y) * q.z);
}

/// Value noise in [-1, 1].
fn grain(p: vec2<f32>, frame: f32) -> f32 {
    let i = floor(p);
    let f = smoothstep(vec2(0.0), vec2(1.0), fract(p));
    let a = hash(vec3(i, frame));
    let b = hash(vec3(i + vec2(1.0, 0.0), frame));
    let c = hash(vec3(i + vec2(0.0, 1.0), frame));
    let d = hash(vec3(i + vec2(1.0, 1.0), frame));
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y) * 2.0 - 1.0;
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(screen));
    let scale = size.y / 1080.0;
    let px = scale / size;
    let uv = in.uv;
    let centred = (uv - 0.5) * 2.0;

    let split = (vec2(SPLIT_CENTRE, 0.0) + centred * SPLIT_EDGE) * px;
    var col = vec3(
        feed(uv + split, px).r,
        feed(uv, px).g,
        feed(uv - split, px).b,
    );

    let luma = dot(col, vec3(0.299, 0.587, 0.114));
    col = mix(vec3(luma), col, SATURATION);
    col = (col - 0.5) * CONTRAST + 0.5;

    col += grain(uv * size / (GRAIN_SIZE * scale), floor(dvr.time * GRAIN_RATE)) * GRAIN;

    // goggle vignette: a round cutout with a fairly hard edge, in units of the half-diagonal
    let v = length((uv - 0.5) * size) / length(0.5 * size);
    col *= (1.0 - 0.3 * v * v * v * v) * smoothstep(VIGNETTE_EDGE, VIGNETTE - 0.03, v);

    return vec4(pow(clamp(col, vec3(0.0), vec3(1.0)), vec3(2.2)), 1.0);
}
