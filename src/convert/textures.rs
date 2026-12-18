//! THPG textures: .tex directories, DXT decoding and PNG writing.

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

    pub fn has_alpha(&self) -> bool {
        self.rgba().chunks_exact(4).any(|p| p[3] < 255)
    }

    /// Translucent rather than a cut-out: a quarter of the pixels or more with partial alpha (glass, gauze), or
    /// partial values in another channel used as a mask.
    pub fn soft_alpha(&self, channel: usize) -> bool {
        let p = self.rgba();
        let n = p.len() / 4;
        p.chunks_exact(4)
            .filter(|px| 24 < px[channel] && px[channel] < 232)
            .count()
            * 4
            >= n
    }

    /// An RGB tangent-space normal map: bluish violet, red and green around mid grey, blue high.
    pub fn looks_normal(&self) -> bool {
        *self.normal.get_or_init(|| {
            let p = self.rgba();
            let n = (self.w * self.h) as f64;
            let sum = |c: usize| p.chunks_exact(4).map(|px| px[c] as u64).sum::<u64>() as f64 / n;
            let (r, g, b) = (sum(0), sum(1), sum(2));
            let min_b = p.chunks_exact(4).map(|px| px[2]).min().unwrap_or(0);
            (r - 128.0).abs() < 24.0 && (g - 128.0).abs() < 24.0 && b > 200.0 && min_b > 100
        })
    }

    /// Mean RGBA, 0-1.
    pub fn mean(&self) -> [f64; 4] {
        let p = self.rgba();
        let n = (self.w * self.h) as f64;
        std::array::from_fn(|c| {
            p.chunks_exact(4).map(|px| px[c] as u64).sum::<u64>() as f64 / n / 255.0
        })
    }

    /// A small flat-colour texture (32×32 white or grey) that fills a slot without adding detail.
    pub fn placeholder(&self) -> bool {
        if self.w.max(self.h) > 64 {
            return false;
        }
        let p = self.rgba();
        (0..3).all(|c| {
            let (lo, hi) = p
                .chunks_exact(4)
                .fold((255u8, 0u8), |(lo, hi), px| (lo.min(px[c]), hi.max(px[c])));
            (hi as i32 - lo as i32) < 24
        })
    }

    /// When this is a cut-out mask (opaque greyscale with dark and light areas): its grey values.
    pub fn cutout_mask(&self) -> Option<&Mask> {
        self.mask
            .get_or_init(|| {
                let p = self.rgba();
                let n = self.w * self.h;
                let grey = p.chunks_exact(4).all(|px| {
                    (px[0] as i32 - px[1] as i32).abs() < 16
                        && (px[0] as i32 - px[2] as i32).abs() < 16
                        && px[3] == 255
                });
                let dark = p.chunks_exact(4).filter(|px| px[0] < 40).count();
                let light = p.chunks_exact(4).filter(|px| px[0] >= 128).count();
                (grey && dark.min(light) > n / 20)
                    .then(|| (self.w, self.h, p.chunks_exact(4).map(|px| px[0]).collect()))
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
fn dxt_decode(data: &[u8], w: usize, h: usize, dxt5: bool) -> Vec<u8> {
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
            let co;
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
                co = o + 8;
            } else {
                co = o;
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

/// PNG bytes; RGB when every pixel is opaque.
pub fn png(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let data: Vec<u8>;
    let pixels = if opaque {
        enc.set_color(png::ColorType::Rgb);
        data = rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        &data[..]
    } else {
        enc.set_color(png::ColorType::Rgba);
        rgba
    };
    let mut writer = enc.write_header().expect("png header");
    writer.write_image_data(pixels).expect("png data");
    writer.finish().expect("png end");
    out
}

/// RGBA of a DXT5nm normal map (x in alpha, y in green) with z rebuilt, as a standard tangent-space map.
/// Maps that already are RGB normal maps are kept.
pub fn normal_map(tex: &Texture) -> Vec<u8> {
    let mut p = tex.rgba().to_vec();
    if tex.looks_normal() {
        return p;
    }
    for px in p.chunks_exact_mut(4) {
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
    for px in p.chunks_exact_mut(4) {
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
