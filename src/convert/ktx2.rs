//! Writes textures as KTX2: RGBA8 with a mip chain, zstd-compressed.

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
pub fn encode(rgba: &[u8], w: usize, h: usize, kind: Kind) -> Vec<u8> {
    let lut: Vec<f32> = (0..256).map(|v| srgb_to_linear(v as f32 / 255.0)).collect();
    let decode = |c: usize, v: u8| -> f32 {
        match kind {
            Kind::Colour | Kind::Soft if c < 3 => lut[v as usize],
            Kind::Normal if c < 3 => v as f32 / 127.5 - 1.0,
            _ => v as f32 / 255.0,
        }
    };
    let encode = |c: usize, v: f32| -> u8 {
        let v = match kind {
            Kind::Colour | Kind::Soft if c < 3 => linear_to_srgb(v),
            Kind::Normal if c < 3 => v * 0.5 + 0.5,
            _ => v,
        };
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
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
        (level, lw, lh) = halved(&level, lw, lh, kind == Kind::Normal);
        let alpha = coverage.map(|c| covered_alpha(&level, lw, c));
        levels.push(
            level
                .iter()
                .enumerate()
                .flat_map(|(i, p)| {
                    std::array::from_fn::<u8, 4, _>(|c| match (&alpha, c) {
                        (Some(a), 3) => encode(c, a[i]),
                        _ => encode(c, p[c]),
                    })
                })
                .collect(),
        );
    }
    write_ktx2(w, h, &levels)
}

/// The next mip level (2×2 box filter) and its size; `normal`: its vectors renormalised.
fn halved(level: &[[f32; 4]], w: usize, h: usize, normal: bool) -> (Vec<[f32; 4]>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut next = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0.0f32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = level[(y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)];
                for c in 0..4 {
                    sum[c] += p[c] * 0.25;
                }
            }
            if normal {
                let len = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
                if len > 1e-6 {
                    for v in &mut sum[..3] {
                        *v /= len;
                    }
                } else {
                    sum[..3].copy_from_slice(&[0.0, 0.0, 1.0]);
                }
            }
            next.push(sum);
        }
    }
    (next, nw, nh)
}

/// A cut-out's alpha in a mip level `w` wide: the level 0 share of texels (`coverage`) passes, the rest fails, for any
/// cut-off in 0.25-0.75. An ordered dither breaks ties once the pattern has averaged out (a distant fence), else they'd
/// all pass or all fail.
fn covered_alpha(level: &[[f32; 4]], w: usize, coverage: f32) -> Vec<f32> {
    let alpha: Vec<f32> = level
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let b = BAYER[(i / w) % 4][(i % w) % 4] as f32;
            p[3] + ((b + 0.5) / 16.0 - 0.5) * ALPHA_DITHER
        })
        .collect();
    let n = alpha.len();
    let pass = ((coverage * n as f32).round() as usize).min(n);
    let mut sorted = alpha.clone();
    sorted.sort_unstable_by(f32::total_cmp);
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
    alpha
        .iter()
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
}

pub fn srgb_to_linear(v: f32) -> f32 {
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
