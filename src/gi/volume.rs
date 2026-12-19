//! The probe volume in its texture layout, shared with the bake threads, and its upload to the GPU, box by box.

use std::sync::{Arc, Mutex, RwLock};

use bevy::{
    prelude::*,
    render::{
        render_asset::RenderAssets,
        render_resource::{
            Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect,
        },
        renderer::RenderQueue,
        texture::GpuImage,
    },
};

/// Values are stored divided by this, to stay in f16 range.
pub(super) const SCALE: f32 = 1000.0;
/// Texels per probe: 6 ambient cube faces, then 4 of depth moments.
pub(super) const SLOTS: usize = 10;
/// Z blocks in the texture: X, Y, Z light, then 2 of moments.
const BLOCKS: u32 = SLOTS as u32 / 2;
/// Bytes per texel: Rgba16Float.
const TEXEL: usize = 8;

pub(super) type Probe = [Vec4; SLOTS];

/// Probes on a regular grid, at cell centres, stored as `bevy_pbr`'s irradiance
/// volume shader reads them: an Rgba16Float 3D texture with Y doubled (positive
/// faces, then negative) and Z tripled (X, Y, Z axes). Each probe is an ambient
/// cube: per side, the cosine-weighted light arriving from it, divided by π
/// (Bevy's convention) and by [`SCALE`]; alpha is the share of that side that
/// sees the sky, which the patched `bevy_pbr` scales reflections by.
///
/// Two more Z blocks hold DDGI-style depth moments, so the shader can ignore
/// probes that can't see the surface (light bleeding through walls). Per face
/// (same halves as the light): the mean distance to geometry and its square,
/// X in RG and Y in BA of block 3, Z in RG of block 4. Probes inside geometry
/// have zero moments: they see nothing, so they only count when nothing else does.
pub(super) struct Volume {
    pub min: Vec3,
    pub spacing: Vec3,
    pub dims: UVec3,
    pub data: Vec<u8>,
    /// Whether each probe is outside geometry.
    pub valid: Vec<bool>,
    /// Bumped whenever the volume is replaced, so stale bakes and uploads are dropped.
    pub serial: u32,
}

impl Volume {
    pub fn new(min: Vec3, spacing: Vec3, dims: UVec3, serial: u32) -> Self {
        let n = (dims.x * dims.y * dims.z) as usize;
        Self {
            min,
            spacing,
            dims,
            data: vec![0; n * SLOTS * TEXEL],
            valid: vec![true; n],
            serial,
        }
    }

    pub fn size(&self) -> Extent3d {
        Extent3d {
            width: self.dims.x,
            height: 2 * self.dims.y,
            depth_or_array_layers: BLOCKS * self.dims.z,
        }
    }

    pub fn index(&self, c: UVec3) -> usize {
        (c.x + self.dims.x * (c.y + self.dims.y * c.z)) as usize
    }

    pub fn position(&self, c: UVec3) -> Vec3 {
        self.min + (c.as_vec3() + 0.5) * self.spacing
    }

    /// Where slot `f` of probe `c` sits in the texture.
    fn texel(&self, c: UVec3, f: usize) -> UVec3 {
        let (block, negative) = (f as u32 / 2, f as u32 % 2);
        UVec3::new(c.x, c.y + negative * self.dims.y, c.z + block * self.dims.z)
    }

    fn offset(&self, c: UVec3, f: usize) -> usize {
        let t = self.texel(c, f);
        let s = self.size();
        (t.x + s.width * (t.y + s.height * t.z)) as usize * TEXEL
    }

    fn get(&self, c: UVec3, f: usize) -> Vec4 {
        let at = self.offset(c, f);
        let v = |i: usize| {
            half::f16::from_le_bytes([self.data[at + 2 * i], self.data[at + 2 * i + 1]]).to_f32()
        };
        let s = if f < 6 { SCALE } else { 1.0 };
        Vec4::new(v(0) * s, v(1) * s, v(2) * s, v(3))
    }

    pub fn faces(&self, c: UVec3) -> Probe {
        std::array::from_fn(|f| self.get(c, f))
    }

    pub fn set(&mut self, c: UVec3, faces: &Probe) {
        for (f, value) in faces.iter().enumerate() {
            let at = self.offset(c, f);
            for (i, v) in value.to_array().into_iter().enumerate() {
                let v = if i < 3 && f < 6 { v / SCALE } else { v };
                self.data[at + 2 * i..at + 2 * i + 2]
                    .copy_from_slice(&half::f16::from_f32(v).to_le_bytes());
            }
        }
    }

    /// The nearest probe's light on a surface facing `n`.
    pub fn sample(&self, p: Vec3, n: Vec3) -> Vec3 {
        let c = ((p - self.min) / self.spacing)
            .floor()
            .max(Vec3::ZERO)
            .as_uvec3()
            .min(self.dims - 1);
        let nn = n * n;
        let pick = |pos: f32, a: usize| self.get(c, 2 * a + (pos < 0.0) as usize).xyz();
        pick(n.x, 0) * nn.x + pick(n.y, 1) * nn.y + pick(n.z, 2) * nn.z
    }

    pub fn transform(&self) -> Transform {
        let size = self.dims.as_vec3() * self.spacing;
        Transform::from_translation(self.min + size / 2.0).with_scale(size)
    }

    /// Probes inside walls take their open neighbours' light, so nothing leaks through.
    pub fn fill(&mut self, coords: &[UVec3]) {
        const NEIGHBOURS: [IVec3; 6] = [
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ];
        let mut pending: Vec<UVec3> = coords
            .iter()
            .copied()
            .filter(|&c| !self.valid[self.index(c)])
            .collect();
        for _ in 0..4 {
            let filled: Vec<(UVec3, Probe)> = pending
                .iter()
                .filter_map(|&c| {
                    let mut sum = [Vec4::ZERO; SLOTS];
                    let mut n = 0;
                    for o in NEIGHBOURS {
                        let q = c.as_ivec3() + o;
                        if q.cmplt(IVec3::ZERO).any() || q.cmpge(self.dims.as_ivec3()).any() {
                            continue;
                        }
                        let q = q.as_uvec3();
                        if self.valid[self.index(q)] {
                            sum.iter_mut().zip(self.faces(q)).for_each(|(s, f)| *s += f);
                            n += 1;
                        }
                    }
                    (n > 0).then(|| {
                        let mut probe = sum.map(|s| s / n as f32);
                        // still inside geometry, so it sees nothing
                        probe[6..].fill(Vec4::ZERO);
                        (c, probe)
                    })
                })
                .collect();
            if filled.is_empty() {
                break;
            }
            for (c, faces) in &filled {
                self.set(*c, faces);
                let i = self.index(*c);
                self.valid[i] = true;
            }
            pending.retain(|&c| !self.valid[self.index(c)]);
        }
    }

    /// Stores freshly baked probes, then fills in those inside geometry.
    pub fn store(&mut self, coords: &[UVec3], probes: Vec<(Probe, bool)>) {
        for (&c, (faces, inside)) in coords.iter().zip(probes) {
            self.set(c, &faces);
            let i = self.index(c);
            self.valid[i] = !inside;
        }
        self.fill(coords);
    }
}

/// Every probe coordinate in the box `lo..hi`, X fastest.
pub(super) fn coords(lo: UVec3, hi: UVec3) -> impl Iterator<Item = UVec3> {
    (lo.z..hi.z).flat_map(move |z| {
        (lo.y..hi.y).flat_map(move |y| (lo.x..hi.x).map(move |x| UVec3::new(x, y, z)))
    })
}

/// The volume, shared with bake threads and the render world, and the boxes of probes waiting to be written into
/// its texture.
#[derive(Resource, Clone, Default)]
pub(super) struct Shared(pub Arc<SharedInner>);

#[derive(Default)]
pub(super) struct SharedInner {
    pub volume: RwLock<Option<Volume>>,
    pub uploads: Mutex<Uploads>,
}

#[derive(Default)]
pub(super) struct Uploads {
    pub image: Option<AssetId<Image>>,
    /// The volume these boxes belong to.
    pub serial: u32,
    pub boxes: Vec<[UVec3; 2]>,
}

/// Writes baked boxes into the volume's texture, slot by slot.
pub(super) fn upload(
    shared: Res<Shared>,
    images: Res<RenderAssets<GpuImage>>,
    queue: Res<RenderQueue>,
) {
    let (serial, boxes, gpu) = {
        let mut uploads = shared.0.uploads.lock().unwrap();
        if uploads.boxes.is_empty() {
            return;
        }
        // the texture may not exist yet: keep the uploads until it does
        let Some(gpu) = uploads.image.and_then(|id| images.get(id)) else {
            return;
        };
        (uploads.serial, std::mem::take(&mut uploads.boxes), gpu)
    };
    let volume = shared.0.volume.read().unwrap();
    let Some(volume) = volume.as_ref().filter(|v| v.serial == serial) else {
        return;
    };
    for [lo, hi] in boxes {
        let size = hi - lo;
        let row = size.x as usize * TEXEL;
        for f in 0..SLOTS {
            let mut bytes = Vec::with_capacity(row * (size.y * size.z) as usize);
            for z in lo.z..hi.z {
                for y in lo.y..hi.y {
                    let at = volume.offset(UVec3::new(lo.x, y, z), f);
                    bytes.extend_from_slice(&volume.data[at..at + row]);
                }
            }
            let origin = volume.texel(lo, f);
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &gpu.texture,
                    mip_level: 0,
                    origin: Origin3d {
                        x: origin.x,
                        y: origin.y,
                        z: origin.z,
                    },
                    aspect: TextureAspect::All,
                },
                &bytes,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row as u32),
                    rows_per_image: Some(size.y),
                },
                Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: size.z,
                },
            );
        }
    }
}
