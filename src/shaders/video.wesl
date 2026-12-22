// libfpv's video feed, as the goggles show it: the camera's fisheye lens, and with the effects
// on (libfpv's F8 > Camera) the analog link's noise, the camera's resolution and aspect, digital
// breakup, and the analog OSD inside the signal. A port of libfpv's fpv_video_gl3.h; its maths
// work in GL's coordinates (y up), so render targets are sampled through `samp` (y flipped).
// The scene comes in linear and goes out linear; the signal in between holds gamma values.
// fs_tryp is the TRYP Digital look (after the game TRYP), a further pass over the lens' picture.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Params {
    rect: vec4<f32>,
    interf: vec4<f32>,
    upset: vec4<f32>,
    raster: vec2<f32>,
    k: vec2<f32>,
    digital: vec2<f32>,
    rows: vec2<f32>,
    tex_size: vec2<f32>,
    target_size: vec2<f32>,
    noise: f32,
    res: f32,
    osd_in: f32,
    pic_aspect: f32,
    scene_aspect: f32,
    zoom: f32,
    direct: f32,
    luma_cycles: f32,
    chroma_cycles: f32,
    subcarrier: f32,
    sharpen: f32,
    parity: f32,
    roll: f32,
    seed: f32,
    active_lines: f32,
    total_lines: f32,
    blocks: f32,
    softness: f32,
    osd_lines: f32,
    osd_aspect: f32,
    samples: f32,
}

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var osd: texture_2d<f32>;
@group(0) @binding(2) var lines: texture_2d<f32>;
@group(0) @binding(3) var history: texture_2d<f32>;
@group(0) @binding(4) var noise_tex: texture_2d<f32>;
@group(0) @binding(5) var smp: sampler;
@group(0) @binding(6) var<uniform> u: Params;

const PI: f32 = 3.14159265;
const TO_YIQ = mat3x3<f32>(0.299, 0.596, 0.211, 0.587, -0.274, -0.523, 0.114, -0.322, 0.312);
const TO_RGB = mat3x3<f32>(1.0, 1.0, 1.0, 0.956, -0.272, -1.106, 0.621, -0.647, 1.703);
const LUMA = vec3<f32>(0.299, 0.587, 0.114);

fn gl_mod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3(0.0), vec3(1.0));
    return select(1.055 * pow(x, vec3(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3(0.0031308));
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

/// A render target at GL coordinates (y up).
fn samp(t: texture_2d<f32>, p: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, smp, vec2(p.x, 1.0 - p.y), 0.0);
}

/// GL's uv (y up) of a fragment.
fn gl_uv(in: FullscreenVertexOutput) -> vec2<f32> {
    return vec2(in.uv.x, 1.0 - in.uv.y);
}

// Dave Hoskins' hash without sine: the same on every GPU
fn h13(q: vec3<f32>) -> f32 {
    var p = fract(q * 0.1031);
    p += dot(p, p.zyx + 31.32);
    return fract((p.x + p.y) * p.z);
}

fn gn(p: vec3<f32>) -> f32 {
    return (h13(p) + h13(p + vec3(17.1, 3.7, 9.3)) - 1.0) * 2.45;
}

// picture (0..1, y up) to the scene texture through the lens
fn scene_uv(p: vec2<f32>) -> vec2<f32> {
    let scale = vec2(u.pic_aspect, 1.0) / (0.5 * sqrt(u.pic_aspect * u.pic_aspect + 1.0));
    let c = (p - 0.5) * scale;
    let r2 = dot(c, c);
    var d = c * (1.0 + u.k.x * r2 + u.k.y * r2 * r2) / u.zoom / scale;
    let s = u.pic_aspect / u.scene_aspect;
    if s <= 1.0 {
        d.x *= s;
    } else {
        d.y /= s;
    }
    return d + 0.5;
}

fn tap(p: vec2<f32>) -> vec3<f32> {
    if u.direct > 0.5 {
        return samp(scene, p).rgb;
    }
    let s = scene_uv(p);
    if s.x < 0.0 || s.x > 1.0 || s.y < 0.0 || s.y > 1.0 {
        return vec3(0.0);
    }
    return to_srgb(samp(scene, s).rgb);
}

// The OSD chip's picture (360 font pixels by osd_lines, premultiplied, nearest), on the chip's
// own grid: a font pixel two samples wide and one field line tall, column 0 nine samples into
// the line, NTSC's 13 rows from two field lines above the picture, PAL's 16 filling its lines;
// NTSC with 16 rows scaled to fit 0.95 of the picture. Read at the field's own frame line
// between the four nearest font pixels, each step kept to about a sample or a line.
fn osd_texel(i: f32, ln: f32) -> vec4<f32> {
    if i < 0.0 || i >= 360.0 || ln < 0.0 || ln >= u.osd_lines {
        return vec4(0.0);
    }
    return textureLoad(osd, vec2<i32>(i32(i), i32(ln)), 0);
}

fn osd_chip(x_in: f32, line: f32) -> vec4<f32> {
    var x = x_in;
    if u.res < 0.5 {
        x = (x - 0.5) * u.pic_aspect / u.osd_aspect + 0.5;
    }
    if u.osd_in < 0.5 {
        return vec4(0.0);
    }
    var s = vec2(1.0, 1.0);
    var left = 9.0;
    var top = select(u.active_lines - u.osd_lines, -4.0, u.active_lines < 288.0);
    if u.osd_lines > u.active_lines {
        s = vec2(0.95, 0.95 * u.active_lines / u.osd_lines);
        left = 360.0 * (1.0 - s.x);
        top = u.active_lines - u.osd_lines * s.y;
    }
    let gx = (x * 720.0 - left) / (2.0 * s.x) - 0.5;
    let gy = (2.0 * line + u.parity + 0.5 - top) / (2.0 * s.y) - 0.5;
    let ix = floor(gx);
    let iy = floor(gy);
    let f = clamp((vec2(gx - ix, gy - iy) - 0.5) * (2.0 * s) + 0.5, vec2(0.0), vec2(1.0));
    return mix(
        mix(osd_texel(ix, iy), osd_texel(ix + 1.0, iy), f.x),
        mix(osd_texel(ix, iy + 1.0), osd_texel(ix + 1.0, iy + 1.0), f.x),
        f.y
    );
}

// Mode 1: an analog field.
@fragment
fn fs_analog(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let uv = gl_uv(in);
    let raster = u.raster;
    let px = vec2(floor(in.position.x), raster.y - 1.0 - floor(in.position.y));
    let res = u.res > 0.5;
    let up = select(1.0, floor(raster.y / u.active_lines + 0.5), res);
    let from_top = raster.y - 1.0 - px.y;
    let line_f = select((1.0 - uv.y) * u.active_lines, floor(from_top / up), res);
    let sub = select(0.0, from_top - line_f * up, res);
    let rolled = gl_mod(line_f + u.roll * u.total_lines, u.total_lines);
    let line = floor(rolled);
    var t0 = vec4(0.0, 0.0, 1.0, 1.0);
    var t1 = vec4(0.5, 0.5, 0.5, 0.5);
    if u.noise > 0.5 {
        t0 = textureLoad(lines, vec2<i32>(0, i32(line)), 0);
        t1 = textureLoad(lines, vec2<i32>(1, i32(line)), 0);
    }
    var shift = 0.0;
    if u.noise > 0.5 {
        shift = (floor(t1.r * 255.0 + 0.5) * 256.0 + floor(t1.g * 255.0 + 0.5)) / 65535.0 * 0.5 - 0.25;
    }
    let blank = rolled >= u.active_lines;
    let y_top = select(rolled / u.active_lines, (2.0 * line + u.parity + 2.0 * (sub + 0.5) / up) / (2.0 * u.active_lines), res);
    var x = select(uv.x, (px.x + 0.5) / raster.x, res) + shift;
    var xn = select(uv.x, (floor(px.x / up) + 0.5) * up / raster.x, res) + shift;
    let wrap = select(select(0.0, 1.035, xn < 0.0), -1.035, xn > 1.0);
    x += wrap;
    xn += wrap;
    let porch = wrap != 0.0 && (xn < 0.0 || xn > 1.0);
    let p = vec2(x, 1.0 - y_top);
    var yiq: vec3<f32>;
    let ph = 2.0 * PI * (x * u.subcarrier + 0.5 * line + 0.5 * u.parity);
    let carrier = vec2(cos(ph), sin(ph));
    if res {
        let sl = 0.25 / u.luma_cycles;
        let sc = 0.35 / u.chroma_cycles;
        var y_sum = 0.0;
        var y_ring = 0.0;
        var wsum = 0.0;
        var wide = vec3(0.0);
        var wcs = 0.0;
        for (var i = -3; i <= 3; i++) {
            let fi = f32(i);
            let w = exp(-0.5 * (fi * 0.75) * (fi * 0.75));
            let q = p + vec2(fi * 0.75 * sl, 0.0);
            let y = dot(tap(q), LUMA);
            y_sum += w * y;
            wsum += w;
            if abs(i) >= 2 {
                y_ring += y * 0.25;
            }
            wide += w * tap(p + vec2(fi * 0.75 * sc + 0.3 * sc, 0.0));
            wcs += w;
        }
        y_sum /= wsum;
        wide /= wcs;
        y_sum += 0.6 * u.sharpen * (y_sum - y_ring);
        y_sum = mix(y_sum, dot(wide, LUMA), 0.2);
        yiq = vec3(y_sum, (TO_YIQ * wide).yz);
        let hp = 0.5 / u.subcarrier;
        let yc = dot(tap(p), LUMA);
        let yhf = yc - 0.5 * (dot(tap(p + vec2(hp, 0.0)), LUMA) + dot(tap(p - vec2(hp, 0.0)), LUMA));
        yiq = vec3(yiq.x, yiq.yz + 0.45 * yhf * carrier);
    } else {
        yiq = TO_YIQ * tap(p);
    }
    // the OSD chip switches the video to its black or white level after the camera
    var osd_a = 0.0;
    if u.osd_in > 0.5 && !blank {
        let s1 = 1.0 / 720.0;
        let oc = osd_chip(xn, line);
        let ol = osd_chip(xn - s1, line);
        let orr = osd_chip(xn + s1, line);
        let ol2 = osd_chip(xn - 2.0 * s1, line);
        let or2 = osd_chip(xn + 2.0 * s1, line);
        let a = 0.7 * oc.a + 0.15 * (ol.a + orr.a);
        let oy = 1.1 * (0.7 * oc.r + 0.15 * (ol.r + orr.r));
        let y0 = yiq.x;
        yiq = vec3(yiq.x * (1.0 - a) + oy, yiq.yz * (1.0 - a));
        osd_a = a;
        // NTSC cross-colour over the OSD's one-pixel strokes
        var cx = vec2(0.0);
        var cw = 1.0;
        if oc.a + ol.a + orr.a + ol2.a + or2.a > 0.0 {
            cw = 0.0;
            for (var k = -4; k <= 4; k++) {
                let fk = f32(k);
                let xs = xn + fk * s1;
                let o = osd_chip(xs, line);
                let w = exp(-0.08 * fk * fk);
                let phk = 2.0 * PI * (xs * u.subcarrier + 0.5 * u.parity);
                cx += w * (o.r + (1.0 - o.a) * y0) * vec2(cos(phk), sin(phk));
                cw += w;
            }
        }
        yiq = vec3(yiq.x, yiq.yz + 0.35 * cx / cw);
    }
    if porch {
        yiq = vec3(0.0);
    }
    if u.noise > 0.5 {
        let grain = t0.r * 0.5;
        let density = t0.g * t0.g * t0.g;
        var chroma = t0.b;
        let pic = t0.a;
        let hue = (t1.a - 0.5) * 2.0 * PI + 2.0 * PI * u.upset.w * xn;
        // the link's noise at this sample of the line (fs_noise)
        let si = select(min(floor(uv.x * u.samples), u.samples - 1.0), floor(px.x / up), res);
        let na = textureLoad(noise_tex, vec2<i32>(i32(si), i32(line)), 0);
        let nb = textureLoad(noise_tex, vec2<i32>(i32(si + u.samples), i32(line)), 0);
        let g = (na.r - 0.5) * 4.9;
        let snow = na.a * 3.0 - 1.0;
        let gcol = (na.gb - 0.5) * 4.9;
        if blank {
            yiq = vec3(0.01, 0.0, 0.0);
            chroma = 0.0;
        }
        yiq = vec3(mix(snow, yiq.x, pic), yiq.yz * pic);
        let cs = cos(hue);
        let sn = sin(hue);
        var iq = mat2x2<f32>(cs, sn, -sn, cs) * yiq.yz * chroma * (1.0 + u.upset.x);
        iq += u.upset.yz * clamp(yiq.x, 0.0, 1.0) * chroma;
        var luma = yiq.x + grain * g;
        iq += grain * 1.0 * gcol * chroma;
        if osd_a > 0.0 {
            let wc = xn * 90.0;
            let wi = floor(wc);
            let wf = wc - wi;
            let wd = vec3(0.0, floor(line * 0.25), u.seed);
            let wash = mix(
                vec2(gn(wd + vec3(wi, 23.0, 0.0)), gn(wd + vec3(wi, 41.0, 0.0))),
                vec2(gn(wd + vec3(wi + 1.0, 23.0, 0.0)), gn(wd + vec3(wi + 1.0, 41.0, 0.0))),
                wf
            );
            iq += osd_a * clamp(luma, 0.0, 1.0) * (grain * 3.0 * wash + grain * 2.0 * gcol) * chroma;
        }
        // FM clicks
        if density > 0.0 && nb.r < 0.999 {
            let lum = clamp(luma, 0.0, 1.0);
            let dens = density * (0.15 + 1.7 * lum * lum) * smoothstep(0.004, 0.04, density);
            if nb.r < dens {
                var pol = select(-1.0, 1.0, nb.a > 0.75);
                if nb.a < 0.25 {
                    pol = select(-1.0, 1.0, lum < 0.4);
                }
                let hue_k = 2.0 * PI * nb.g;
                let sat = nb.b;
                luma += pol * (1.0 - 0.6 * sat) * 0.9;
                iq += vec2(cos(hue_k), sin(hue_k)) * sat * 0.6 * max(chroma, 0.2);
            }
        }
        // motor and ESC noise on the power wiring, and the line's own offset
        luma += u.interf.x * sin(2.0 * PI * (xn * u.interf.y + line * u.interf.z + u.interf.w));
        luma += t1.b - 0.5;
        yiq = vec3(luma, iq);
    }
    return vec4(clamp(TO_RGB * yiq, vec3(0.0), vec3(1.0)), 1.0);
}

fn box_tap(p: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let o = 0.25 * size;
    return 0.25 * (tap(p + vec2(-o.x, -o.y)) + tap(p + vec2(o.x, -o.y)) + tap(p + vec2(-o.x, o.y)) + tap(p + vec2(o.x, o.y)));
}

// Mode 2: a digital frame.
@fragment
fn fs_digital(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let p = gl_uv(in);
    var c = select(tap(p), box_tap(p, 1.0 / u.raster), u.res > 0.5);
    let bsize = 16.0 / u.digital;
    let b = floor(p / bsize);
    if u.softness > 0.0 {
        let bc = (b + 0.5) * bsize;
        let dc = box_tap(bc, bsize);
        let mid = box_tap(p, bsize * 0.5);
        c = mix(c, mix(mid, dc, 0.35 * u.softness), u.softness);
    }
    if u.noise > 0.5 && u.blocks > 0.0 {
        let q = vec3(b, u.seed);
        let run_start = floor(b.x / 6.0);
        let run = h13(vec3(run_start, b.y, u.seed + 3.1));
        let run_len = 1.0 + floor(h13(vec3(run_start, b.y, u.seed + 9.7)) * 6.0);
        let in_run = run < u.blocks * 0.7 && b.x - run_start * 6.0 < run_len;
        if in_run || h13(q) < u.blocks * 0.3 {
            let kind = h13(q + 5.5);
            if kind < 0.6 {
                let mv = (vec2(h13(q + 1.1), h13(q + 2.2)) - 0.5) * bsize * 3.0;
                c = samp(history, p + mv).rgb;
            } else if kind < 0.9 {
                let dc = box_tap((b + 0.5) * bsize, bsize);
                var y = TO_YIQ * dc;
                y = vec3(y.x, y.yz + (vec2(h13(vec3(run_start, b.y, u.seed + 3.3)), h13(vec3(run_start, b.y, u.seed + 4.4))) - 0.5) * 0.18);
                let f = fract(p / bsize) * 2.0 - 1.0;
                y.x += 0.08 * (h13(q + 6.6) - 0.5) * (f.x + f.y);
                c = TO_RGB * y;
            } else {
                let f = fract(p / bsize);
                let s = cos(PI * floor(h13(q + 7.7) * 8.0) * f.x) * cos(PI * floor(h13(q + 8.8) * 8.0) * f.y);
                c = clamp(box_tap((b + 0.5) * bsize, bsize) + 0.25 * s * vec3(0.8, 1.0, 0.7), vec3(0.0), vec3(1.0));
            }
        }
    }
    return vec4(clamp(c, vec3(0.0), vec3(1.0)), 1.0);
}

// Mode 3: the camera's sensor at its own pixels, each the light over its whole area.
@fragment
fn fs_sensor(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let uv = gl_uv(in);
    var c = vec3(0.0);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            c += tap(clamp(uv + (vec2(f32(i), f32(j)) - 1.5) * 0.25 / u.raster, vec2(0.0), vec2(1.0)));
        }
    }
    return vec4(c / 16.0, 1.0);
}

// Mode 4: the link's noise at the signal's own samples, two samples' worth of texels across
// by the field's total lines (a row a transmitted line, from the top). Left half: grain,
// colour speckle and snow; right half: the FM click over the sample.
@fragment
fn fs_noise(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let px = floor(in.position.xy);
    let i = select(px.x - u.samples, px.x, px.x < u.samples);
    let line = px.y;
    let t1 = textureLoad(lines, vec2<i32>(1, i32(line)), 0);
    let shift = (floor(t1.r * 255.0 + 0.5) * 256.0 + floor(t1.g * 255.0 + 0.5)) / 65535.0 * 0.5 - 0.25;
    var xn = (i + 0.5) / u.samples + shift;
    xn += select(select(0.0, 1.035, xn < 0.0), -1.035, xn > 1.0);
    let sd = vec3(0.0, line, u.seed);
    if px.x < u.samples {
        let gc = xn * u.luma_cycles * 2.0;
        let gi = floor(gc);
        let gf = gc - gi;
        let g = mix(gn(sd + vec3(gi, 0.0, 0.0)), gn(sd + vec3(gi + 1.0, 0.0, 0.0)), gf);
        let cc = xn * 360.0;
        let ci = floor(cc);
        let cf = cc - ci;
        let gcol = mix(
            vec2(gn(sd + vec3(ci, 51.0, 0.0)), gn(sd + vec3(ci, 77.0, 0.0))),
            vec2(gn(sd + vec3(ci + 1.0, 51.0, 0.0)), gn(sd + vec3(ci + 1.0, 77.0, 0.0))),
            cf
        );
        let sc2 = xn * 260.0;
        let si = floor(sc2);
        let sf = sc2 - si;
        let snow = 0.42 + 0.30 * mix(gn(sd + vec3(si, 9.0, 1.0)), gn(sd + vec3(si + 1.0, 9.0, 1.0)), sf) + 0.12 * g;
        return vec4(g / 4.9 + 0.5, gcol / 4.9 + 0.5, (snow + 1.0) / 3.0);
    }
    let kc = xn * 360.0;
    let k0 = floor(kc);
    var c = vec4(1.0, 0.0, 0.0, 0.0);
    for (var j = 0; j < 2; j++) {
        let cell = k0 - f32(j);
        let cq = sd + vec3(cell, 0.0, 33.0);
        let dist = kc - cell - h13(cq + 1.3) * 0.5;
        let len = 0.35 + 0.6 * h13(cq + 2.9);
        let r = h13(cq);
        if dist >= 0.0 && dist <= len && r < c.r {
            var pol = 0.0;
            if h13(cq + 4.7) >= 0.85 {
                pol = select(0.5, 1.0, h13(cq + 6.1) < 0.5);
            }
            c = vec4(r, h13(cq + 7.7), h13(cq + 8.3), pol);
        }
    }
    return c;
}

// The goggles: the signal scaled into the picture rectangle, black around it. rows: field
// lines and parity (0 lines: progressive).
@fragment
fn fs_present(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    if u.direct > 0.5 {
        let uv = scene_uv(gl_uv(in));
        if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) {
            return vec4(0.0, 0.0, 0.0, 1.0);
        }
        return vec4(samp(scene, uv).rgb, 1.0);
    }
    let frag = vec2(in.position.x, u.target_size.y - in.position.y);
    var p = (frag - u.rect.xy) / u.rect.zw;
    if p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    if u.rows.x > 0.0 {
        // bob: a field's lines sit half a line lower when it carries the odd lines
        let from_top = (1.0 - p.y) * u.rows.x - 0.5 * u.rows.y;
        p.y = 1.0 - from_top / u.rows.x;
    }
    // the goggles' scaler: bilinear, each step kept to about a screen pixel
    let t = p * u.tex_size - 0.5;
    let i = floor(t);
    let f = clamp((t - i - 0.5) * max(u.rect.zw / u.tex_size, vec2(1.0)) + 0.5, vec2(0.0), vec2(1.0));
    return vec4(to_linear(samp(scene, (i + f + 0.5) / u.tex_size).rgb), 1.0);
}

// TRYP Digital: the digital goggles of the game TRYP, over the lens' picture: the encoder smears fine detail (mostly
// horizontally), the camera over-sharpens it back with wide halos, the colour channels split
// towards the edges, and there's sensor grain, muted colour and a rounded goggle vignette. The
// OSD (rasterised by libfpv, straight alpha) goes in first, so it gets the same treatment.
// Sizes are in pixels at 1080p and scale with the resolution; u.seed is the time in seconds.

const TRYP_SMEAR: f32 = 1.5;
const TRYP_SHARPEN_RADIUS: f32 = 2.5;
const TRYP_SHARPEN: f32 = 1.6;
// red / blue split: sideways everywhere, plus radially towards the edges, px
const TRYP_SPLIT_CENTRE: f32 = 0.8;
const TRYP_SPLIT_EDGE: f32 = 3.0;
const TRYP_SATURATION: f32 = 0.8;
const TRYP_CONTRAST: f32 = 1.05;
// grain strength, cell size (px) and refresh rate (per second)
const TRYP_GRAIN: f32 = 0.035;
const TRYP_GRAIN_SIZE: f32 = 1.5;
const TRYP_GRAIN_RATE: f32 = 30.0;
// radius of the round goggle cutout, a fraction of the half-diagonal, and where it is black
const TRYP_VIGNETTE: f32 = 0.89;
const TRYP_VIGNETTE_EDGE: f32 = 0.9;

fn tryp_fetch(uv: vec2<f32>) -> vec3<f32> {
    let c = pow(max(textureSampleLevel(scene, smp, uv, 0.0).rgb, vec3(0.0)), vec3(1.0 / 2.2));
    let o = textureSampleLevel(osd, smp, uv, 0.0);
    return mix(c, o.rgb, o.a);
}

fn tryp_soft(uv: vec2<f32>, px: vec2<f32>) -> vec3<f32> {
    let d = vec2(px.x * TRYP_SMEAR, 0.0);
    return tryp_fetch(uv) * 0.4 + (tryp_fetch(uv + d) + tryp_fetch(uv - d)) * 0.3;
}

// soft, then sharpened against a wider ring blur (unsharp mask), which gives the halos
fn tryp_feed(uv: vec2<f32>, px: vec2<f32>) -> vec3<f32> {
    let s = tryp_soft(uv, px);
    var blur = vec3(0.0);
    for (var i = 0; i < 8; i++) {
        let a = f32(i) * 0.7853982;
        blur += tryp_fetch(uv + vec2(cos(a) * 1.5, sin(a)) * TRYP_SHARPEN_RADIUS * px);
    }
    return s + TRYP_SHARPEN * (s - blur / 8.0);
}

// value noise in [-1, 1]
fn tryp_grain(p: vec2<f32>, frame: f32) -> f32 {
    let i = floor(p);
    let f = smoothstep(vec2(0.0), vec2(1.0), fract(p));
    let a = h13(vec3(i, frame));
    let b = h13(vec3(i + vec2(1.0, 0.0), frame));
    let c = h13(vec3(i + vec2(0.0, 1.0), frame));
    let d = h13(vec3(i + vec2(1.0, 1.0), frame));
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y) * 2.0 - 1.0;
}

@fragment
fn fs_tryp(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(scene));
    let scale = size.y / 1080.0;
    let px = scale / size;
    let uv = in.uv;
    let centred = (uv - 0.5) * 2.0;

    let split = (vec2(TRYP_SPLIT_CENTRE, 0.0) + centred * TRYP_SPLIT_EDGE) * px;
    var col = vec3(
        tryp_feed(uv + split, px).r,
        tryp_feed(uv, px).g,
        tryp_feed(uv - split, px).b,
    );

    col = mix(vec3(dot(col, LUMA)), col, TRYP_SATURATION);
    col = (col - 0.5) * TRYP_CONTRAST + 0.5;

    col += tryp_grain(uv * size / (TRYP_GRAIN_SIZE * scale), floor(u.seed * TRYP_GRAIN_RATE)) * TRYP_GRAIN;

    let v = length((uv - 0.5) * size) / length(0.5 * size);
    col *= (1.0 - 0.3 * v * v * v * v) * smoothstep(TRYP_VIGNETTE_EDGE, TRYP_VIGNETTE - 0.03, v);

    return vec4(pow(clamp(col, vec3(0.0), vec3(1.0)), vec3(2.2)), 1.0);
}
