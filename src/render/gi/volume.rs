//! The sparse probe volume in its texture layout, shared with the bake threads, and its upload to the GPU, brick by
//! brick.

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
/// Probes per brick side: the unit of storage, baking and uploading. Must match `BRICK` in the patched
/// `bevy_pbr`'s `irradiance_volume.wesl`.
pub(super) const BRICK: u32 = 4;
/// A brick's block of texels in the atlas: Y doubled (positive faces, then negative), Z quintupled (X, Y, Z light,
/// then 2 of moments).
const BLOCK: UVec3 = UVec3::new(BRICK, 2 * BRICK, 5 * BRICK);
/// Bytes per texel: Rgba16Float.
const TEXEL: usize = 8;
const BLOCK_BYTES: usize = (BLOCK.x * BLOCK.y * BLOCK.z) as usize * TEXEL;
const PROBES_PER_BRICK: usize = BRICK.pow(3) as usize;
/// Most texels per texture axis.
const MAX_TEXELS: u32 = 2048;
const EMPTY: u32 = u32::MAX;

pub(super) type Probe = [Vec4; SLOTS];

/// Probes on a regular grid, at cell centres, kept only in the bricks of [`BRICK`]? probes that light some surface
/// (see `geometry::occupancy`). Each probe is an ambient cube: per side, the cosine-weighted light arriving from it,
/// divided by ? (Bevy's convention) and by [`SCALE`]; alpha is the share of that side that sees the sky, which the
/// patched `bevy_pbr` scales reflections by.
///
/// Per side, DDGI-style depth moments too, so the shader can ignore probes that can't see the surface (light
/// bleeding through walls): the mean distance to geometry and its square. Probes inside geometry have zero moments:
/// they see nothing, so they only count when nothing else does.
///
/// It is one Rgba16Float 3D texture, read by the patched `bevy_pbr`'s `irradiance_volume.wesl`:
/// - the atlas: per brick, a block of `BRICK ? 2?BRICK ? 5?BRICK` texels, blocks X fastest. Within a block, probe
///   `l`'s slot `f` sits at `(l.x, l.y + (f % 2)?BRICK, l.z + (f / 2)?BRICK)`: light X, Y, Z in blocks 0-2
///   (positive faces, then negative), moments in blocks 3 (X in RG, Y in BA) and 4 (Z in RG).
/// - after it in Z, the brick index: one texel per grid brick (X fastest, in the texture's texel order), holding its
///   block's coordinates in the atlas and 1 in alpha, or all 0 for an empty brick.
/// - in the very last texel, the header: the grid's bricks per axis, and the Z where the index starts.
pub(super) struct Volume {
    pub min: Vec3,
    pub spacing: Vec3,
    /// Bricks per axis of the grid.
    pub bricks: UVec3,
    /// Per grid brick, X fastest: its slot in the atlas, or [`EMPTY`].
    slots: Vec<u32>,
    /// Per slot, its grid brick.
    pub list: Vec<UVec3>,
    /// Blocks per axis of the atlas.
    atlas: UVec3,
    /// Z layers of the brick index.
    index_layers: u32,
    /// Per slot, its block, as uploaded.
    data: Vec<u8>,
    /// The brick index and the header, as uploaded.
    index: Vec<u8>,
    /// Per probe of each slot, whether it is outside geometry.
    valid: Vec<bool>,
    /// Bumped whenever the volume is replaced, so stale bakes and uploads are dropped.
    pub serial: u32,
}

impl Volume {
    /// The bricks of the grid with `bricks` per axis that are `occupied` (per brick, X fastest); `None` when they
    /// don't fit in a texture.
    pub fn new(
        min: Vec3,
        spacing: Vec3,
        bricks: UVec3,
        occupied: &[bool],
        serial: u32,
    ) -> Option<Self> {
        let list: Vec<UVec3> = coords(UVec3::ZERO, bricks)
            .zip(occupied)
            .filter_map(|(b, &o)| o.then_some(b))
            .collect();
        let (atlas, index_layers) = shape(bricks, list.len())?;
        let (w, h) = (atlas.x * BLOCK.x, atlas.y * BLOCK.y);
        let mut slots = vec![EMPTY; occupied.len()];
        let mut index = vec![0; (w * h * index_layers) as usize * TEXEL];
        for (slot, &b) in list.iter().enumerate() {
            let i = (b.x + bricks.x * (b.y + bricks.y * b.z)) as usize;
            slots[i] = slot as u32;
            let a = slot_coords(atlas, slot as u32);
            write_texel(
                &mut index,
                i,
                Vec4::new(a.x as f32, a.y as f32, a.z as f32, 1.0),
            );
        }
        let header = Vec4::new(
            bricks.x as f32,
            bricks.y as f32,
            bricks.z as f32,
            (atlas.z * BLOCK.z) as f32,
        );
        let last = index.len() / TEXEL - 1;
        write_texel(&mut index, last, header);
        Some(Self {
            min,
            spacing,
            bricks,
            data: vec![0; list.len() * BLOCK_BYTES],
            valid: vec![true; list.len() * PROBES_PER_BRICK],
            slots,
            list,
            atlas,
            index_layers,
            index,
            serial,
        })
    }

    /// Probes per axis of the grid.
    pub fn dims(&self) -> UVec3 {
        self.bricks * BRICK
    }

    pub fn size(&self) -> Extent3d {
        Extent3d {
            width: self.atlas.x * BLOCK.x,
            height: self.atlas.y * BLOCK.y,
            depth_or_array_layers: self.atlas.z * BLOCK.z + self.index_layers,
        }
    }

    /// The texture's size in bytes.
    pub fn bytes(&self) -> usize {
        let s = self.size();
        (s.width * s.height * s.depth_or_array_layers) as usize * TEXEL
    }

    /// Kept bricks.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Probe `c`'s random seed: its index in the grid.
    pub fn seed(&self, c: UVec3) -> u32 {
        let d = self.dims();
        c.x + d.x * (c.y + d.y * c.z)
    }

    pub fn position(&self, c: UVec3) -> Vec3 {
        self.min + (c.as_vec3() + 0.5) * self.spacing
    }

    /// Probe `c`'s slot and its place in the brick, if its brick is kept.
    fn locate(&self, c: UVec3) -> Option<(usize, UVec3)> {
        let b = c / BRICK;
        let slot = self.slots[(b.x + self.bricks.x * (b.y + self.bricks.y * b.z)) as usize];
        (slot != EMPTY).then(|| (slot as usize, c - b * BRICK))
    }

    /// Probe `c`'s index among the kept probes.
    fn probe(&self, c: UVec3) -> Option<usize> {
        self.locate(c)
            .map(|(slot, l)| slot * PROBES_PER_BRICK + (l.x + BRICK * (l.y + BRICK * l.z)) as usize)
    }

    /// Where slot `f` of probe `l` in a block sits, in bytes from the block's start.
    fn offset(l: UVec3, f: usize) -> usize {
        let (block, negative) = (f as u32 / 2, f as u32 % 2);
        let t = UVec3::new(l.x, l.y + negative * BRICK, l.z + block * BRICK);
        (t.x + BLOCK.x * (t.y + BLOCK.y * t.z)) as usize * TEXEL
    }

    fn get(&self, slot: usize, l: UVec3, f: usize) -> Vec4 {
        let at = slot * BLOCK_BYTES + Self::offset(l, f);
        let v = |i: usize| {
            half::f16::from_le_bytes([self.data[at + 2 * i], self.data[at + 2 * i + 1]]).to_f32()
        };
        let s = if f < 6 { SCALE } else { 1.0 };
        Vec4::new(v(0) * s, v(1) * s, v(2) * s, v(3))
    }

    pub fn faces(&self, c: UVec3) -> Option<Probe> {
        let (slot, l) = self.locate(c)?;
        Some(std::array::from_fn(|f| self.get(slot, l, f)))
    }

    pub fn set(&mut self, c: UVec3, faces: &Probe) {
        let Some((slot, l)) = self.locate(c) else {
            return;
        };
        for (f, value) in faces.iter().enumerate() {
            let at = slot * BLOCK_BYTES + Self::offset(l, f);
            let value = if f < 6 {
                (value.xyz() / SCALE).extend(value.w)
            } else {
                *value
            };
            write_texel(&mut self.data[at..at + TEXEL], 0, value);
        }
    }

    /// The nearest probe's light on a surface facing `n`; nothing where no brick is kept.
    pub fn sample(&self, p: Vec3, n: Vec3) -> Vec3 {
        let c = ((p - self.min) / self.spacing)
            .floor()
            .max(Vec3::ZERO)
            .as_uvec3()
            .min(self.dims() - 1);
        let Some((slot, l)) = self.locate(c) else {
            return Vec3::ZERO;
        };
        let nn = n * n;
        let pick = |pos: f32, a: usize| self.get(slot, l, 2 * a + (pos < 0.0) as usize).xyz();
        pick(n.x, 0) * nn.x + pick(n.y, 1) * nn.y + pick(n.z, 2) * nn.z
    }

    pub fn transform(&self) -> Transform {
        let size = self.dims().as_vec3() * self.spacing;
        Transform::from_translation(self.min + size / 2.0).with_scale(size)
    }

    /// Every kept probe, brick by brick.
    pub fn probes(&self) -> impl Iterator<Item = UVec3> + '_ {
        (0..self.len() as u32).flat_map(|s| self.brick_probes(s))
    }

    /// Every probe of slot `slot`'s brick.
    pub fn brick_probes(&self, slot: u32) -> impl Iterator<Item = UVec3> + use<> {
        let lo = self.list[slot as usize] * BRICK;
        coords(lo, lo + BRICK)
    }

    /// Where slot `slot`'s block starts in the texture, and its texels.
    pub fn block(&self, slot: u32) -> (UVec3, &[u8]) {
        let at = slot as usize * BLOCK_BYTES;
        (
            slot_coords(self.atlas, slot) * BLOCK,
            &self.data[at..at + BLOCK_BYTES],
        )
    }

    /// Where the brick index starts in the texture, its size, and its texels.
    pub fn index(&self) -> (UVec3, Extent3d, &[u8]) {
        let s = self.size();
        (
            UVec3::new(0, 0, self.atlas.z * BLOCK.z),
            Extent3d {
                depth_or_array_layers: self.index_layers,
                ..s
            },
            &self.index,
        )
    }

    fn valid(&self, c: UVec3) -> bool {
        self.probe(c).is_some_and(|i| self.valid[i])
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
        let dims = self.dims().as_ivec3();
        let mut pending: Vec<UVec3> = coords
            .iter()
            .copied()
            .filter(|&c| self.probe(c).is_some_and(|i| !self.valid[i]))
            .collect();
        for _ in 0..4 {
            let filled: Vec<(UVec3, Probe)> = pending
                .iter()
                .filter_map(|&c| {
                    let mut sum = [Vec4::ZERO; SLOTS];
                    let mut n = 0;
                    for o in NEIGHBOURS {
                        let q = c.as_ivec3() + o;
                        if q.cmplt(IVec3::ZERO).any() || q.cmpge(dims).any() {
                            continue;
                        }
                        let q = q.as_uvec3();
                        if self.valid(q)
                            && let Some(faces) = self.faces(q)
                        {
                            sum.iter_mut().zip(faces).for_each(|(s, f)| *s += f);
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
                if let Some(i) = self.probe(*c) {
                    self.valid[i] = true;
                }
            }
            pending.retain(|&c| !self.valid(c));
        }
    }

    /// Stores freshly baked probes, then fills in those inside geometry.
    pub fn store(&mut self, coords: &[UVec3], probes: Vec<(Probe, bool)>) {
        for (&c, (faces, inside)) in coords.iter().zip(probes) {
            self.set(c, &faces);
            if let Some(i) = self.probe(c) {
                self.valid[i] = !inside;
            }
        }
        self.fill(coords);
    }

    /// Marks every probe outside geometry.
    pub fn validate_all(&mut self) {
        self.valid.fill(true);
    }

    /// The probes' texels and validity, for the cache.
    pub fn contents(&self) -> (Vec<u8>, Vec<bool>) {
        (self.data.clone(), self.valid.clone())
    }

    /// Replaces the probes with cached ones; `false` when they're for another size.
    pub fn restore(&mut self, data: Vec<u8>, valid: Vec<bool>) -> bool {
        if data.len() != self.data.len() || valid.len() != self.valid.len() {
            return false;
        }
        self.data = data;
        self.valid = valid;
        true
    }
}

/// The atlas's blocks per axis and the index's Z layers for `n` kept bricks of a grid with `bricks` per axis; `None`
/// when they don't fit in a texture.
fn shape(bricks: UVec3, n: usize) -> Option<(UVec3, u32)> {
    if bricks.max_element() > MAX_TEXELS {
        return None;
    }
    let n = n.max(1) as u32;
    // roughly a cube of texels
    let side = ((n as usize * BLOCK_BYTES / TEXEL) as f32).cbrt();
    let max = UVec3::splat(MAX_TEXELS) / BLOCK;
    // Power-of-two rows and planes let the shader address the brick index with shifts.
    let axis = |block, limit| {
        ((side / block as f32).ceil() as u32)
            .next_power_of_two()
            .min(limit)
    };
    let x = axis(BLOCK.x, max.x);
    let y = axis(BLOCK.y, max.y);
    let atlas = UVec3::new(x, y, n.div_ceil(x * y));
    // the header takes the last texel
    let cells = bricks.x * bricks.y * bricks.z + 1;
    let index_layers = cells.div_ceil(atlas.x * BLOCK.x * atlas.y * BLOCK.y);
    (atlas.z * BLOCK.z + index_layers <= MAX_TEXELS).then_some((atlas, index_layers))
}

/// Where slot `slot` sits in an atlas of `atlas` blocks per axis, X fastest.
fn slot_coords(atlas: UVec3, slot: u32) -> UVec3 {
    UVec3::new(
        slot % atlas.x,
        (slot / atlas.x) % atlas.y,
        slot / (atlas.x * atlas.y),
    )
}

/// Writes `v` as Rgba16Float into texel `i` of `bytes`.
fn write_texel(bytes: &mut [u8], i: usize, v: Vec4) {
    for (k, v) in v.to_array().into_iter().enumerate() {
        let at = i * TEXEL + 2 * k;
        bytes[at..at + 2].copy_from_slice(&half::f16::from_f32(v).to_le_bytes());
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
    /// The volume these belong to.
    pub serial: u32,
    /// Whether the brick index and header are still to be written.
    pub index: bool,
    /// Slots whose blocks changed.
    pub slots: Vec<u32>,
}

impl Uploads {
    /// A restored cache can contain over 14,000 writes. Limit the cost per frame.
    fn take_batch(&mut self) -> Vec<u32> {
        const LIMIT: usize = 384;
        if self.slots.len() <= LIMIT {
            return std::mem::take(&mut self.slots);
        }
        self.slots.drain(..LIMIT).collect()
    }
}

/// Writes the brick index and changed blocks into the volume's texture.
pub(super) fn upload(
    shared: Res<Shared>,
    images: Res<RenderAssets<GpuImage>>,
    queue: Res<RenderQueue>,
) {
    let (serial, index, slots, gpu) = {
        let mut uploads = shared.0.uploads.lock().unwrap();
        if uploads.slots.is_empty() && !uploads.index {
            return;
        }
        // the texture may not exist yet: keep the uploads until it does
        let Some(gpu) = uploads.image.and_then(|id| images.get(id)) else {
            return;
        };
        (
            uploads.serial,
            std::mem::take(&mut uploads.index),
            uploads.take_batch(),
            gpu,
        )
    };
    let volume = shared.0.volume.read().unwrap();
    let Some(volume) = volume.as_ref().filter(|v| v.serial == serial) else {
        return;
    };
    let write = |origin: UVec3, size: Extent3d, bytes: &[u8]| {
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
            bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * TEXEL as u32),
                rows_per_image: Some(size.height),
            },
            size,
        );
    };
    if index {
        let (origin, size, bytes) = volume.index();
        write(origin, size, bytes);
    }
    let size = Extent3d {
        width: BLOCK.x,
        height: BLOCK.y,
        depth_or_array_layers: BLOCK.z,
    };
    for slot in slots {
        let (origin, bytes) = volume.block(slot);
        write(origin, size, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_uploads_span_frames_without_dropping_bricks() {
        let mut uploads = Uploads {
            slots: (0..14_378).collect(),
            ..default()
        };
        let mut sent = uploads.take_batch();
        assert!(!uploads.slots.is_empty());
        uploads.slots.push(14_378);
        while !uploads.slots.is_empty() {
            let batch = uploads.take_batch();
            assert!(!batch.is_empty());
            sent.extend(batch);
        }
        assert!(sent.into_iter().eq(0..14_379));
    }
}
