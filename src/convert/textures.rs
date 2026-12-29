//! THPG textures: .tex directories, DXT decoding and KTX2 writing (mip chains, zstd).

use std::{collections::HashMap, sync::OnceLock};

use super::pak::{be16, be32};

const TEX_MAGIC: &[u8] = b"\xfa\xce\xca\xa7";
/// Descriptor format byte; 0x86 = DXT1.
const DXT5: u8 = 0x88;
/// Zone-wide top-down maps (lightmap atlases) are the only textures this large.
pub const WORLD_SIZE: u16 = 1024;

/// A cut-out mask: width, height and grey bytes.
pub type Mask = (usize, usize, Vec<u8>);

pub struct Texture {
    pub key: u32,
    pub w: usize,
    pub h: usize,
    dxt5: bool,
    pub usage: u8,
    data: Vec<u8>,
    rgba: OnceLock<Vec<u8>>,
    normal: OnceLock<bool>,
    mask: OnceLock<Option<Mask>>,
}

impl Texture {
    /// Base mip level as RGBA.
    pub fn rgba(&self) -> &[u8] {
        self.rgba
            .get_or_init(|| dxt_decode(&self.data, self.w, self.h, self.dxt5))
    }

    fn pixels(&self) -> &[[u8; 4]] {
        self.rgba().as_chunks().0
    }

    /// Mean of channel `c`, 0-255.
    fn channel_mean(&self, c: usize) -> f64 {
        let sum: u64 = self.pixels().iter().map(|px| px[c] as u64).sum();
        sum as f64 / (self.w * self.h) as f64
    }

    pub fn has_alpha(&self) -> bool {
        self.pixels().iter().any(|p| p[3] < 255)
    }

    /// Translucent rather than a cut-out: a quarter of the pixels or more with partial alpha (glass, gauze), or
    /// partial values in another channel used as a mask.
    pub fn soft_alpha(&self, channel: usize) -> bool {
        let p = self.pixels();
        p.iter()
            .filter(|px| 24 < px[channel] && px[channel] < 232)
            .count()
            * 4
            >= p.len()
    }

    /// An RGB tangent-space normal map: bluish violet, red and green around mid grey, blue high.
    pub fn looks_normal(&self) -> bool {
        *self.normal.get_or_init(|| {
            let (r, g, b) = (
                self.channel_mean(0),
                self.channel_mean(1),
                self.channel_mean(2),
            );
            let min_b = self.pixels().iter().map(|px| px[2]).min().unwrap_or(0);
            (r - 128.0).abs() < 24.0 && (g - 128.0).abs() < 24.0 && b > 200.0 && min_b > 100
        })
    }

    /// Mean RGBA, 0-1.
    pub fn mean(&self) -> [f64; 4] {
        std::array::from_fn(|c| self.channel_mean(c) / 255.0)
    }

    /// Mean linear RGB of the texels a cut-out keeps (alpha at least half).
    pub fn cutout_colour(&self) -> [f64; 3] {
        let (mut sum, mut count) = ([0.0; 3], 0);
        for px in self.pixels().iter().filter(|p| p[3] >= 128) {
            for (s, &v) in sum.iter_mut().zip(px) {
                *s += f64::from(srgb_to_linear(f32::from(v) / 255.0));
            }
            count += 1;
        }
        sum.map(|s| s / f64::from(count.max(1)))
    }

    /// A small flat-colour texture (32×32 white or grey) that fills a slot without adding detail. Alpha must be flat
    /// too: a flat colour with a shaped alpha is a cut-out (the museum's black strips).
    pub fn placeholder(&self) -> bool {
        if self.w.max(self.h) > 64 {
            return false;
        }
        let p = self.pixels();
        (0..4).all(|c| {
            let (lo, hi) = p
                .iter()
                .fold((255u8, 0u8), |(lo, hi), px| (lo.min(px[c]), hi.max(px[c])));
            (hi as i32 - lo as i32) < 24
        })
    }

    /// When this is a cut-out mask (opaque greyscale with dark and light areas): its grey values.
    pub fn cutout_mask(&self) -> Option<&Mask> {
        self.mask
            .get_or_init(|| {
                let p = self.pixels();
                let grey = p.iter().all(|px| {
                    (px[0] as i32 - px[1] as i32).abs() < 16
                        && (px[0] as i32 - px[2] as i32).abs() < 16
                        && px[3] == 255
                });
                let dark = p.iter().filter(|px| px[0] < 40).count();
                let light = p.iter().filter(|px| px[0] >= 128).count();
                (grey && dark.min(light) > self.w * self.h / 20)
                    .then(|| (self.w, self.h, p.iter().map(|px| px[0]).collect()))
            })
            .as_ref()
    }
}

/// Textures by key from a .tex directory and its .tvx pixel data.
///
/// .tex: header (+6 u16 count, +8 table offset), then 0x30-byte entries: +3 usage, +4 key, +8 u16 w, h,
/// +0x1C .tvx offset, +0x20 size, +0x28 descriptor pointer (first byte = format).
pub fn load_textures(tex: &[u8], tvx: &[u8]) -> HashMap<u32, Texture> {
    let mut out = HashMap::new();
    if tex.len() < 4 || &tex[..4] != TEX_MAGIC {
        return out;
    }
    let (n, base) = (be16(tex, 6) as usize, be32(tex, 8) as usize);
    for i in 0..n {
        let e = base + 0x30 * i;
        let key = be32(tex, e + 4);
        let (w, h) = (be16(tex, e + 8) as usize, be16(tex, e + 10) as usize);
        let (off, size) = (be32(tex, e + 0x1C) as usize, be32(tex, e + 0x20) as usize);
        let fmt = tex[be32(tex, e + 0x28) as usize];
        let data = tvx[off.min(tvx.len())..(off + size).min(tvx.len())].to_vec();
        out.insert(
            key,
            Texture {
                key,
                w,
                h,
                dxt5: fmt == DXT5,
                usage: tex[e + 3],
                data,
                rgba: OnceLock::new(),
                normal: OnceLock::new(),
                mask: OnceLock::new(),
            },
        );
    }
    out
}

fn c565(c: u16) -> [u32; 3] {
    let c = c as u32;
    [
        (c >> 11) * 255 / 31,
        ((c >> 5) & 63) * 255 / 63,
        (c & 31) * 255 / 31,
    ]
}

/// Base level of a DXT1/DXT5 texture (PC block layout, little-endian) -> RGBA rows.
pub fn dxt_decode(data: &[u8], w: usize, h: usize, dxt5: bool) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    let (bw, bh, bs) = (
        w.div_ceil(4).max(1),
        h.div_ceil(4).max(1),
        if dxt5 { 16 } else { 8 },
    );
    let byte = |i: usize| data.get(i).copied().unwrap_or(0);
    let mut o = 0;
    for by in 0..bh {
        for bx in 0..bw {
            let mut al = [0u32; 8];
            let mut abits = 0u64;
            // DXT5: an alpha block, then the colour block
            let co = if dxt5 { o + 8 } else { o };
            if dxt5 {
                let (a0, a1) = (byte(o) as u32, byte(o + 1) as u32);
                abits = (0..6).map(|k| (byte(o + 2 + k) as u64) << (8 * k)).sum();
                al[0] = a0;
                al[1] = a1;
                if a0 > a1 {
                    for i in 1..7 {
                        al[1 + i] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
                    }
                } else {
                    for i in 1..5 {
                        al[1 + i] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
                    }
                    al[6] = 0;
                    al[7] = 255;
                }
            }
            let c0 = u16::from_le_bytes([byte(co), byte(co + 1)]);
            let c1 = u16::from_le_bytes([byte(co + 2), byte(co + 3)]);
            let bits = u32::from_le_bytes([byte(co + 4), byte(co + 5), byte(co + 6), byte(co + 7)]);
            let (p0, p1) = (c565(c0), c565(c1));
            let pal: [[u32; 4]; 4] = if c0 > c1 || dxt5 {
                [
                    [p0[0], p0[1], p0[2], 255],
                    [p1[0], p1[1], p1[2], 255],
                    [
                        (2 * p0[0] + p1[0]) / 3,
                        (2 * p0[1] + p1[1]) / 3,
                        (2 * p0[2] + p1[2]) / 3,
                        255,
                    ],
                    [
                        (p0[0] + 2 * p1[0]) / 3,
                        (p0[1] + 2 * p1[1]) / 3,
                        (p0[2] + 2 * p1[2]) / 3,
                        255,
                    ],
                ]
            } else {
                [
                    [p0[0], p0[1], p0[2], 255],
                    [p1[0], p1[1], p1[2], 255],
                    [
                        (p0[0] + p1[0]) / 2,
                        (p0[1] + p1[1]) / 2,
                        (p0[2] + p1[2]) / 2,
                        255,
                    ],
                    [0, 0, 0, 0],
                ]
            };
            for py in 0..4 {
                let y = by * 4 + py;
                if y >= h {
                    break;
                }
                let row = (y * w + bx * 4) * 4;
                for px in 0..4 {
                    if bx * 4 + px >= w {
                        break;
                    }
                    let i = py * 4 + px;
                    let c = pal[((bits >> (2 * i)) & 3) as usize];
                    let p = row + px * 4;
                    out[p] = c[0] as u8;
                    out[p + 1] = c[1] as u8;
                    out[p + 2] = c[2] as u8;
                    out[p + 3] = if dxt5 {
                        al[((abits >> (3 * i)) & 7) as usize] as u8
                    } else {
                        c[3] as u8
                    };
                }
            }
            o += bs;
        }
    }
    out
}

/// How a texture's mip levels are averaged.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// sRGB colour (glTF base colours): averaged in linear.
    Colour,
    /// Read raw by the shader (the layered materials' textures, masks): averaged as stored.
    Linear,
    /// Tangent-space normal map: averaged as vectors and renormalised.
    Normal,
    /// sRGB colour whose alpha is soft throughout (particles): never treated as a cut-out.
    Soft,
}

/// 4×4 ordered dither.
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Range of the dither added to cut-out alpha before ranking texels in a mip.
const ALPHA_DITHER: f32 = 0.1;

/// KTX2 bytes: RGBA8 with a full box-filtered mip chain, each level zstd-compressed. Cut-out alpha keeps its level 0
/// coverage in every mip, so foliage doesn't thin out with distance, nor fences turn solid where their wires
/// average out (dithered then).
pub fn ktx2(rgba: &[u8], w: usize, h: usize, kind: Kind) -> Vec<u8> {
    let lut: Vec<f32> = (0..256).map(|v| srgb_to_linear(v as f32 / 255.0)).collect();
    let decode = |c: usize, v: u8| -> f32 {
        match kind {
            Kind::Colour | Kind::Soft if c < 3 => lut[v as usize],
            Kind::Normal if c < 3 => v as f32 / 127.5 - 1.0,
            _ => v as f32 / 255.0,
        }
    };
    let pixels: &[[u8; 4]] = rgba.as_chunks().0;
    let mut level: Vec<[f32; 4]> = pixels
        .iter()
        .map(|p| std::array::from_fn(|c| decode(c, p[c])))
        .collect();
    // cut-outs: some alpha, mostly hard edges
    let alpha_n = pixels.iter().filter(|p| p[3] < 128).count();
    let partial = pixels.iter().filter(|p| 24 < p[3] && p[3] < 232).count();
    let n0 = w * h;
    let coverage = (kind != Kind::Soft && 0 < alpha_n && alpha_n < n0 && partial * 4 < n0)
        .then(|| (n0 - alpha_n) as f32 / n0 as f32);

    let mut levels = vec![rgba.to_vec()];
    let (mut lw, mut lh) = (w, h);
    while lw > 1 || lh > 1 {
        let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
        let mut next = vec![[0.0f32; 4]; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0.0f32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let sx = (x * 2 + dx).min(lw - 1);
                    let sy = (y * 2 + dy).min(lh - 1);
                    let p = level[sy * lw + sx];
                    for c in 0..4 {
                        sum[c] += p[c] * 0.25;
                    }
                }
                if kind == Kind::Normal {
                    let len = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
                    if len > 1e-6 {
                        for v in &mut sum[..3] {
                            *v /= len;
                        }
                    } else {
                        sum[..3].copy_from_slice(&[0.0, 0.0, 1.0]);
                    }
                }
                next[y * nw + x] = sum;
            }
        }
        // cut-outs: the level 0 share of texels passes, the rest fails, for any cut-off in 0.25-0.75. An ordered
        // dither breaks ties once the pattern has averaged out (a distant fence), else they'd all pass or all fail.
        let alpha: Option<Vec<f32>> = coverage.map(|cov| {
            let a: Vec<f32> = next
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let b = BAYER[(i / nw) % 4][(i % nw) % 4] as f32;
                    p[3] + ((b + 0.5) / 16.0 - 0.5) * ALPHA_DITHER
                })
                .collect();
            let n = a.len();
            let pass = ((cov * n as f32).round() as usize).min(n);
            let mut sorted = a.clone();
            sorted.sort_unstable_by(|x, y| x.total_cmp(y));
            let lo = if pass < n {
                sorted[n - pass - 1]
            } else {
                f32::NEG_INFINITY
            };
            let hi = if pass > 0 {
                sorted[n - pass]
            } else {
                f32::INFINITY
            };
            a.iter()
                .map(|&v| {
                    if v >= hi {
                        0.75 + 0.25 * (v - hi) / (1.0 - hi).max(1e-3)
                    } else if v > lo {
                        0.25 + 0.5 * (v - lo) / (hi - lo)
                    } else {
                        0.25 * v / lo.max(1e-3)
                    }
                })
                .collect()
        });
        let encode = |c: usize, v: f32| -> u8 {
            let v = match kind {
                Kind::Colour | Kind::Soft if c < 3 => linear_to_srgb(v),
                Kind::Normal if c < 3 => v * 0.5 + 0.5,
                _ => v,
            };
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        levels.push(
            next.iter()
                .enumerate()
                .flat_map(|(i, p)| {
                    std::array::from_fn::<u8, 4, _>(|c| match (&alpha, c) {
                        (Some(a), 3) => encode(c, a[i]),
                        _ => encode(c, p[c]),
                    })
                })
                .collect(),
        );
        level = next;
        (lw, lh) = (nw, nh);
    }
    write_ktx2(w, h, &levels)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// A KTX2 container for RGBA8 levels (largest first), zstd supercompressed.
fn write_ktx2(w: usize, h: usize, levels: &[Vec<u8>]) -> Vec<u8> {
    const R8G8B8A8_UNORM: u32 = 37;
    const ZSTD: u32 = 2;
    let n = levels.len();
    let index_end = 80 + 24 * n;
    // Basic data format descriptor: RGBA, 8 bits each, linear, straight alpha
    let mut dfd = Vec::with_capacity(92);
    dfd.extend(92u32.to_le_bytes());
    dfd.extend(0u32.to_le_bytes()); // vendor Khronos, type basic
    dfd.extend((2u32 | (88 << 16)).to_le_bytes()); // version 2, block size
    dfd.extend([1, 1, 1, 0]); // RGBSDA, BT.709, linear, straight alpha
    dfd.extend([0u8; 4]); // 1x1x1x1 texel block
    dfd.extend([4u8, 0, 0, 0, 0, 0, 0, 0]); // bytes per plane
    for (i, channel) in [0u32, 1, 2, 15].into_iter().enumerate() {
        dfd.extend(((i as u32 * 8) | (7 << 16) | (channel << 24)).to_le_bytes());
        dfd.extend(0u32.to_le_bytes());
        dfd.extend(0u32.to_le_bytes());
        dfd.extend(255u32.to_le_bytes());
    }
    let data: Vec<Vec<u8>> = levels
        .iter()
        .map(|l| {
            ruzstd::encoding::compress_to_vec(&l[..], ruzstd::encoding::CompressionLevel::Fastest)
        })
        .collect();
    let mut out = Vec::new();
    out.extend([
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ]);
    for v in [
        R8G8B8A8_UNORM,
        1,
        w as u32,
        h as u32,
        0,
        0,
        1,
        n as u32,
        ZSTD,
    ] {
        out.extend(v.to_le_bytes());
    }
    out.extend((index_end as u32).to_le_bytes());
    out.extend((dfd.len() as u32).to_le_bytes());
    out.extend([0u8; 8]); // no key/value data
    out.extend([0u8; 16]); // no supercompression global data
    // level data follows the descriptor, smallest level first
    let mut offsets = vec![0usize; n];
    let mut at = index_end + dfd.len();
    for i in (0..n).rev() {
        offsets[i] = at;
        at += data[i].len();
    }
    for i in 0..n {
        for v in [offsets[i], data[i].len(), levels[i].len()] {
            out.extend((v as u64).to_le_bytes());
        }
    }
    out.extend(dfd);
    for d in data.iter().rev() {
        out.extend(d);
    }
    out
}

/// RGBA of a DXT5nm normal map (x in alpha, y in green) with z rebuilt, as a standard tangent-space map.
/// Maps that already are RGB normal maps are kept.
pub fn normal_map(tex: &Texture) -> Vec<u8> {
    let mut p = tex.rgba().to_vec();
    if tex.looks_normal() {
        return p;
    }
    for px in p.as_chunks_mut::<4>().0 {
        let (x, y) = (px[3] as f64 / 127.5 - 1.0, px[1] as f64 / 127.5 - 1.0);
        let z = (1.0 - x * x - y * y).max(0.0).sqrt();
        px[0] = px[3];
        px[2] = (z * 127.5 + 127.5) as u8;
        px[3] = 255;
    }
    p
}

/// Car paint: `tint` (gamma, 0-1) under the texture, lerped by its alpha; opaque.
pub fn painted(tex: &Texture, tint: [f64; 4]) -> Vec<u8> {
    let mut p = tex.rgba().to_vec();
    for px in p.as_chunks_mut::<4>().0 {
        let a = px[3] as f64 / 255.0;
        for c in 0..3 {
            let paint = tint[c].clamp(0.0, 1.0) * 255.0;
            px[c] = (paint + (px[c] as f64 - paint) * a).round() as u8;
        }
        px[3] = 255;
    }
    p
}

/// RGBA with a cut-out mask multiplied into alpha (nearest sample, same UVs).
pub fn masked(tex: &Texture, mask: &Mask) -> Vec<u8> {
    let mut p = tex.rgba().to_vec();
    let (mw, mh, grey) = mask;
    for y in 0..tex.h {
        let row = (y * mh / tex.h) * mw;
        for x in 0..tex.w {
            let i = (y * tex.w + x) * 4 + 3;
            p[i] = (p[i] as u32 * grey[row + x * mw / tex.w] as u32 / 255) as u8;
        }
    }
    p
}
