//! Baked global illumination: light probes ray traced on the CPU against the
//! world's triangles, fed to one [`IrradianceVolume`] covering the whole map.
//! It replaces the environment map's diffuse light, so enclosed spaces go dark
//! and sunlit surfaces bounce their colour onto their surroundings.
//!
//! The probes live in world space, in bricks. A quick low-detail pass fills the
//! whole map first; then bricks bake at full detail nearest the camera first,
//! and keep baking in the background until the whole map is done. Once a brick
//! is baked it stays put until the lighting changes, so nothing pops while you
//! fly. When the sun settles after a change, every brick goes stale but keeps
//! its old light until its rebake replaces it, again nearest first. Light
//! bouncing off surfaces comes from the volume itself: the map is baked in
//! [`GiSettings::bounces`] + 1 passes, the first without bounces, each later one adding a bounce.
//! Baked bricks are written into the GPU texture in place.

use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    light::{IrradianceVolume, LightProbe},
    platform::collections::HashMap,
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        render_asset::RenderAssets,
        render_resource::{
            Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect,
            TextureDimension, TextureFormat,
        },
        renderer::RenderQueue,
        texture::GpuImage,
    },
    world_serialization::WorldInstanceReady,
};
use parry3d::{
    bounding_volume::Aabb,
    query::{Ray, RayCast},
    shape::{CompositeShapeRef, TriMesh},
};
use rayon::prelude::*;

use crate::{
    layers::{BlendLayered, BlendStandard, LayeredMaterial},
    sky::SunAngles,
    world::{ShadowProxy, ZoneMesh},
};

pub fn plugin(app: &mut App) {
    let shared = Shared::default();
    app.init_resource::<GiSettings>()
        .init_resource::<Geometry>()
        .init_resource::<Baker>()
        .init_resource::<GiProgress>()
        .init_resource::<GiSuppressed>()
        .insert_resource(shared.clone())
        .add_observer(gather_geometry)
        .add_systems(Update, (schedule, progress).chain());
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .insert_resource(shared)
            .add_systems(Render, upload.in_set(RenderSystems::PrepareResources));
    }
}

#[derive(Resource, Clone, Copy, PartialEq)]
pub struct GiSettings {
    pub enabled: bool,
    /// Multiplies the baked light.
    pub strength: f32,
    /// Multiplies the sky's light in the bake.
    pub sky: f32,
    /// Distance between probes, in metres (at least; the GPU's texture limits may raise it).
    pub spacing: f32,
    /// Share of a probe's rays hitting backfaces above which it counts as inside geometry.
    pub backfaces: f32,
    /// Rays traced per probe: more is smoother, the bake time scales with it.
    pub rays: u32,
    /// Light bounces: each adds a full pass over the map.
    pub bounces: u32,
}

impl Default for GiSettings {
    fn default() -> Self {
        // `THPG_NO_GI=1` starts with it off, for benchmarking
        let enabled = std::env::var_os("THPG_NO_GI").is_none();
        Self {
            enabled,
            strength: 1.0,
            sky: 1.0,
            spacing: 5.5,
            backfaces: 0.3,
            rays: 128,
            bounces: 2,
        }
    }
}

/// Turns GI off without touching the setting: report mode sets it, so reports are taken without GI. The bake is
/// kept and resumes after; only a lighting change meanwhile rebakes it.
#[derive(Resource, Default)]
pub struct GiSuppressed(pub bool);

/// How far the full bake is, 0..1, across all its passes; `None` when not baking.
#[derive(Resource, Default, PartialEq)]
pub struct GiProgress(pub Option<f32>);

fn progress(
    baker: Res<Baker>,
    settings: Res<GiSettings>,
    suppressed: Res<GiSuppressed>,
    mut progress: ResMut<GiProgress>,
) {
    let value = (settings.enabled && !suppressed.0 && baker.started.is_some()).then(|| {
        if !baker.quick_done || baker.baked.is_empty() {
            return 0.0;
        }
        let done = baker
            .baked
            .iter()
            .filter(|&&g| g == baker.generation)
            .count();
        let pass = (baker.pass.max(1) - 1) as f32 + done as f32 / baker.baked.len() as f32;
        (pass / (settings.bounces + 1) as f32).min(1.0)
    });
    progress.set_if_neq(GiProgress(value));
}

/// Probes per brick side: the unit of baking and uploading.
const BRICK: u32 = 16;
/// Probes per bake job, and in the quick first pass.
const JOB_PROBES: u32 = 40_000;
const QUICK_PROBES: f32 = 200_000.0;
/// Headroom above the highest geometry, so flying high stays lit.
const HEADROOM: f32 = 40.0;
/// Seconds of calm after the sun moves, or geometry arrives, before rebaking.
const SUN_DELAY: f64 = 0.3;
const GEOMETRY_DELAY: f64 = 2.0;
/// Values are stored divided by this, to stay in f16 range.
const SCALE: f32 = 1000.0;
/// Texels per probe: 6 ambient cube faces, then 4 of depth moments.
const SLOTS: usize = 10;
/// Z blocks in the texture: X, Y, Z light, then 2 of moments.
const BLOCKS: u32 = SLOTS as u32 / 2;
type Probe = [Vec4; SLOTS];
/// A full-detail zone's triangles, and which mesh entity each came from (for its albedo).
struct ZoneGeo {
    mesh: TriMesh,
    tri_slot: Vec<u32>,
    slots: Vec<Entity>,
    aabb: Aabb,
}

#[derive(Resource, Default)]
struct Geometry {
    zones: Vec<Arc<ZoneGeo>>,
    version: u32,
}

/// Like `drone::gather_collision`: each full-detail zone becomes one triangle mesh.
fn gather_geometry(
    ready: On<WorldInstanceReady>,
    zones: Query<&ZoneMesh, With<WorldAssetRoot>>,
    children: Query<&Children>,
    nodes: Query<(&Transform, Option<&ChildOf>, Option<&Mesh3d>)>,
    proxies: Query<(), With<ShadowProxy>>,
    meshes: Res<Assets<Mesh>>,
    mut geometry: ResMut<Geometry>,
) {
    if !zones.get(ready.entity).is_ok_and(|z| !z.lod) {
        return;
    }
    let (mut vertices, mut indices, mut tri_slot, mut slots) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for entity in children.iter_descendants(ready.entity) {
        let Ok((_, _, Some(Mesh3d(mesh)))) = nodes.get(entity) else {
            continue;
        };
        if proxies.contains(entity) {
            continue;
        }
        let Some(mesh) = meshes.get(mesh) else {
            continue;
        };
        let (Some(positions), Some(mesh_indices)) = (
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|a| a.as_float3()),
            mesh.indices(),
        ) else {
            continue;
        };
        let mut affine = bevy::math::Affine3A::IDENTITY;
        let mut node = Some(entity);
        while let Some(e) = node
            && let Ok((transform, parent, _)) = nodes.get(e)
        {
            affine = transform.compute_affine() * affine;
            node = parent.map(ChildOf::parent);
        }
        let base = vertices.len() as u32;
        vertices.extend(positions.iter().map(|&p| affine.transform_point3(p.into())));
        let mesh_indices: Vec<u32> = mesh_indices.iter().map(|i| base + i as u32).collect();
        let before = indices.len();
        indices.extend(mesh_indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]));
        tri_slot.resize(indices.len(), slots.len() as u32);
        if indices.len() > before {
            slots.push(entity);
        }
    }
    if indices.is_empty() {
        return;
    }
    match TriMesh::new(vertices, indices) {
        Ok(mesh) => {
            let aabb = mesh.local_aabb();
            geometry.zones.push(Arc::new(ZoneGeo {
                mesh,
                tri_slot,
                slots,
                aabb,
            }));
            geometry.version += 1;
        }
        Err(e) => warn!("GI geometry: {e:?}"),
    }
}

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
struct Volume {
    min: Vec3,
    spacing: Vec3,
    dims: UVec3,
    data: Vec<u8>,
    /// Whether each probe is outside geometry.
    valid: Vec<bool>,
    /// Bumped whenever the volume is replaced, so stale uploads are dropped.
    serial: u32,
}

impl Volume {
    fn new(min: Vec3, spacing: Vec3, dims: UVec3, serial: u32) -> Self {
        let n = (dims.x * dims.y * dims.z) as usize;
        Self {
            min,
            spacing,
            dims,
            data: vec![0; n * SLOTS * 8],
            valid: vec![true; n],
            serial,
        }
    }

    fn size(&self) -> Extent3d {
        Extent3d {
            width: self.dims.x,
            height: 2 * self.dims.y,
            depth_or_array_layers: BLOCKS * self.dims.z,
        }
    }

    fn index(&self, c: UVec3) -> usize {
        (c.x + self.dims.x * (c.y + self.dims.y * c.z)) as usize
    }

    fn position(&self, c: UVec3) -> Vec3 {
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
        (t.x + s.width * (t.y + s.height * t.z)) as usize * 8
    }

    fn get(&self, c: UVec3, f: usize) -> Vec4 {
        let at = self.offset(c, f);
        let v = |i: usize| {
            half::f16::from_le_bytes([self.data[at + 2 * i], self.data[at + 2 * i + 1]]).to_f32()
        };
        let s = if f < 6 { SCALE } else { 1.0 };
        Vec4::new(v(0) * s, v(1) * s, v(2) * s, v(3))
    }

    fn faces(&self, c: UVec3) -> Probe {
        std::array::from_fn(|f| self.get(c, f))
    }

    fn set(&mut self, c: UVec3, faces: &Probe) {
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
    fn sample(&self, p: Vec3, n: Vec3) -> Vec3 {
        let c = ((p - self.min) / self.spacing)
            .floor()
            .max(Vec3::ZERO)
            .as_uvec3()
            .min(self.dims - 1);
        let nn = n * n;
        let pick = |pos: f32, a: usize| self.get(c, 2 * a + (pos < 0.0) as usize).xyz();
        pick(n.x, 0) * nn.x + pick(n.y, 1) * nn.y + pick(n.z, 2) * nn.z
    }

    fn transform(&self) -> Transform {
        let size = self.dims.as_vec3() * self.spacing;
        Transform::from_translation(self.min + size / 2.0).with_scale(size)
    }

    /// Probes inside walls take their open neighbours' light, so nothing leaks through.
    fn fill(&mut self, coords: &[UVec3]) {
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
                    for o in [
                        IVec3::X,
                        IVec3::NEG_X,
                        IVec3::Y,
                        IVec3::NEG_Y,
                        IVec3::Z,
                        IVec3::NEG_Z,
                    ] {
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
}

/// The volume, shared with bake threads and the render world, and the regions
/// (probe boxes) waiting to be written into its texture.
#[derive(Resource, Clone, Default)]
struct Shared(Arc<SharedInner>);

#[derive(Default)]
struct SharedInner {
    volume: RwLock<Option<Volume>>,
    uploads: Mutex<Uploads>,
}

#[derive(Default)]
struct Uploads {
    image: Option<AssetId<Image>>,
    serial: u32,
    boxes: Vec<[UVec3; 2]>,
}

fn upload(shared: Res<Shared>, images: Res<RenderAssets<GpuImage>>, queue: Res<RenderQueue>) {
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
        let row = size.x as usize * 8;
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
/// Everything a bake reads, snapshotted on the main thread.
struct Scene {
    zones: Vec<Arc<ZoneGeo>>,
    albedo: Vec<Arc<Vec<Vec3>>>,
    to_sun: Vec3,
    /// Sunlight after the atmosphere, on a surface facing it, divided by π.
    sun: Vec3,
    /// Sky radiance at the horizon and the zenith.
    horizon: Vec3,
    zenith: Vec3,
    /// A probe seeing more backfaces than this is inside geometry: its neighbours fill it in.
    max_backfaces: f32,
    /// A probe with a backface closer than this is behind a wall or under a floor.
    near: f32,
    /// Depth moments clamp distances to this.
    range: f32,
    rays: usize,
}

struct Hit {
    t: f32,
    normal: Vec3,
    back: bool,
    albedo: Vec3,
}

impl Scene {
    fn trace(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<Hit> {
        let ray = Ray::new(origin, dir);
        let mut best: Option<Hit> = None;
        for (zone, albedo) in self.zones.iter().zip(&self.albedo) {
            let limit = best.as_ref().map_or(max, |h| h.t);
            if zone.aabb.cast_local_ray(&ray, limit, true).is_none() {
                continue;
            }
            let Some((tri, hit)) =
                CompositeShapeRef(&zone.mesh).cast_local_ray_and_get_normal(&ray, limit, false)
            else {
                continue;
            };
            let [a, b, c] = zone.mesh.indices()[tri as usize];
            let v = zone.mesh.vertices();
            let n = (v[b as usize] - v[a as usize])
                .cross(v[c as usize] - v[a as usize])
                .normalize_or_zero();
            let back = n.dot(dir) > 0.0;
            best = Some(Hit {
                t: hit.time_of_impact,
                normal: if back { -n } else { n },
                back,
                albedo: albedo[zone.tri_slot[tri as usize] as usize],
            });
        }
        best
    }

    fn occluded(&self, origin: Vec3, dir: Vec3) -> bool {
        let ray = Ray::new(origin, dir);
        self.zones.iter().any(|z| {
            z.aabb.cast_local_ray(&ray, 5000.0, true).is_some()
                && z.mesh.intersects_local_ray(&ray, 5000.0)
        })
    }

    fn sky(&self, dir: Vec3) -> Vec3 {
        if dir.y >= 0.0 {
            self.horizon.lerp(self.zenith, dir.y.sqrt())
        } else {
            // escaped under the map: ground lit by the sun and sky
            0.3 * (self.sun * self.to_sun.y.max(0.0) + self.horizon)
        }
    }

    /// Light arriving at `p` from each side, plus whether `p` is inside geometry.
    /// Light bouncing off hit surfaces comes from `bounce`, the volume as baked so far.
    fn probe(&self, p: Vec3, seed: u32, dirs: &[Vec3], bounce: Option<&Volume>) -> (Probe, bool) {
        let rotation = random_rotation(seed);
        let mut faces = [Vec4::ZERO; 6];
        // per face: weight, weighted distance, weighted squared distance
        let mut moments = [Vec3::ZERO; 6];
        let mut backfaces = 0;
        let mut behind = false;
        for &d in dirs {
            let d = rotation * d;
            let hit = self.trace(p, d, 300.0);
            let t = hit.as_ref().map_or(self.range, |h| h.t.min(self.range));
            let light = match hit {
                None => self.sky(d).extend(1.0),
                Some(hit) => {
                    backfaces += hit.back as u32;
                    behind |= hit.back && hit.t < self.near;
                    let x = p + d * hit.t + hit.normal * 0.05;
                    let facing = hit.normal.dot(self.to_sun);
                    let sun = if facing > 0.0 && !self.occluded(x, self.to_sun) {
                        self.sun * facing
                    } else {
                        Vec3::ZERO
                    };
                    let bounce = match bounce {
                        Some(volume) => volume.sample(x, hit.normal),
                        None => 0.5 * self.horizon.lerp(self.zenith, 0.5),
                    };
                    (hit.albedo * (sun + bounce)).extend(0.0)
                }
            };
            for axis in 0..3 {
                let c = d[axis];
                let f = 2 * axis + (c < 0.0) as usize;
                faces[f] += light * c.abs();
                moments[f] += c * c * Vec3::new(1.0, t, t * t);
            }
        }
        let n = dirs.len() as f32;
        let faces = faces.map(|f| (f * 4.0 / n).min(Vec4::new(f32::MAX, f32::MAX, f32::MAX, 1.0)));
        let m = moments.map(|m| {
            if m.x > 0.0 {
                m.yz() / m.x
            } else {
                Vec2::new(self.range, self.range * self.range)
            }
        });
        let mut probe = [Vec4::ZERO; SLOTS];
        probe[..6].copy_from_slice(&faces);
        for h in 0..2 {
            probe[6 + h] = Vec4::new(m[h].x, m[h].y, m[2 + h].x, m[2 + h].y);
            probe[8 + h] = Vec4::new(m[4 + h].x, m[4 + h].y, 0.0, 0.0);
        }
        (probe, behind || backfaces as f32 / n > self.max_backfaces)
    }

    fn probes(
        &self,
        points: &[(Vec3, u32)],
        bounce: Option<&Volume>,
        cancel: &AtomicBool,
    ) -> Option<Vec<(Probe, bool)>> {
        let dirs = fibonacci_sphere(self.rays);
        let probes = points
            .par_iter()
            .map(|&(p, seed)| {
                if cancel.load(Ordering::Relaxed) {
                    return ([Vec4::ZERO; SLOTS], false);
                }
                self.probe(p, seed, &dirs, bounce)
            })
            .collect();
        (!cancel.load(Ordering::Relaxed)).then_some(probes)
    }

    /// Fills the whole volume from a sparse bake, each probe copying its nearest baked one.
    fn quick(&self, shared: &SharedInner, cancel: &AtomicBool) -> Option<[UVec3; 2]> {
        let (min, spacing, dims, serial) = {
            let guard = shared.volume.read().unwrap();
            let v = guard.as_ref()?;
            (v.min, v.spacing, v.dims, v.serial)
        };
        let position = |c: UVec3| min + (c.as_vec3() + 0.5) * spacing;
        let index = |c: UVec3| c.x + dims.x * (c.y + dims.y * c.z);
        let k = ((dims.x * dims.y * dims.z) as f32 / QUICK_PROBES)
            .cbrt()
            .ceil()
            .max(1.0) as u32;
        let low_dims = (dims + k - 1) / k;
        let mut low = Volume::new(min, spacing * k as f32, low_dims, serial);
        let coords: Vec<UVec3> = (0..low_dims.z)
            .flat_map(|z| {
                (0..low_dims.y).flat_map(move |y| (0..low_dims.x).map(move |x| UVec3::new(x, y, z)))
            })
            .collect();
        let points: Vec<(Vec3, u32)> = coords
            .iter()
            .map(|&c| {
                let f = (c * k + k / 2).min(dims - 1);
                (position(f), index(f))
            })
            .collect();
        let probes = self.probes(&points, None, cancel)?;
        for (&c, (faces, inside)) in coords.iter().zip(probes) {
            low.set(c, &faces);
            let i = low.index(c);
            low.valid[i] = !inside;
        }
        low.fill(&coords);
        let mut guard = shared.volume.write().unwrap();
        let v = guard.as_mut().filter(|v| v.serial == serial)?;
        // copied probes sit elsewhere than their source, so their moments mean nothing: always visible
        let far = Vec4::new(
            self.range,
            self.range * self.range,
            self.range,
            self.range * self.range,
        );
        for z in 0..dims.z {
            for y in 0..dims.y {
                for x in 0..dims.x {
                    let c = UVec3::new(x, y, z);
                    let mut probe = low.faces(c / k);
                    probe[6..].fill(far);
                    v.set(c, &probe);
                }
            }
        }
        v.valid.iter_mut().for_each(|b| *b = true);
        Some([UVec3::ZERO, dims])
    }

    /// Bakes bricks at full detail.
    fn bricks(
        &self,
        shared: &SharedInner,
        bricks: &[UVec3],
        bounce: bool,
        cancel: &AtomicBool,
    ) -> Option<Vec<[UVec3; 2]>> {
        let guard = shared.volume.read().unwrap();
        let v = guard.as_ref()?;
        let serial = v.serial;
        let boxes: Vec<[UVec3; 2]> = bricks
            .iter()
            .map(|&b| [b * BRICK, ((b + 1) * BRICK).min(v.dims)])
            .collect();
        let coords: Vec<UVec3> = boxes
            .iter()
            .flat_map(|&[lo, hi]| {
                (lo.z..hi.z).flat_map(move |z| {
                    (lo.y..hi.y).flat_map(move |y| (lo.x..hi.x).map(move |x| UVec3::new(x, y, z)))
                })
            })
            .collect();
        let points: Vec<(Vec3, u32)> = coords
            .iter()
            .map(|&c| (v.position(c), v.index(c) as u32))
            .collect();
        let probes = self.probes(&points, bounce.then_some(v), cancel)?;
        drop(guard);
        let mut guard = shared.volume.write().unwrap();
        let v = guard.as_mut().filter(|v| v.serial == serial)?;
        for (&c, (faces, inside)) in coords.iter().zip(probes) {
            v.set(c, &faces);
            let i = v.index(c);
            v.valid[i] = !inside;
        }
        v.fill(&coords);
        Some(boxes)
    }
}
fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277803737);
    (w >> 22) ^ w
}

/// Uniformly random (Shoemake), so each probe's rays point in their own directions.
fn random_rotation(seed: u32) -> Quat {
    let a = pcg(seed);
    let b = pcg(a);
    let c = pcg(b);
    let [u1, u2, u3] = [a, b, c].map(|x| x as f32 / u32::MAX as f32);
    let (s, t) = ((1.0 - u1).sqrt(), u1.sqrt());
    let tau = std::f32::consts::TAU;
    Quat::from_xyzw(
        s * (tau * u2).sin(),
        s * (tau * u2).cos(),
        t * (tau * u3).sin(),
        t * (tau * u3).cos(),
    )
}

fn fibonacci_sphere(n: usize) -> Vec<Vec3> {
    (0..n)
        .map(|i| {
            let y = 1.0 - (2.0 * i as f32 + 1.0) / n as f32;
            let r = (1.0 - y * y).sqrt();
            let phi = i as f32 * 2.399_963;
            Vec3::new(r * phi.cos(), y, r * phi.sin())
        })
        .collect()
}

#[derive(bevy::ecs::system::SystemParam)]
struct Materials<'w, 's> {
    query: Query<
        'w,
        's,
        (
            Option<&'static MeshMaterial3d<StandardMaterial>>,
            Option<&'static MeshMaterial3d<LayeredMaterial>>,
            Option<&'static MeshMaterial3d<BlendLayered>>,
            Option<&'static MeshMaterial3d<BlendStandard>>,
        ),
    >,
    standard: Res<'w, Assets<StandardMaterial>>,
    layered: Res<'w, Assets<LayeredMaterial>>,
    blend_layered: Res<'w, Assets<BlendLayered>>,
    blend_standard: Res<'w, Assets<BlendStandard>>,
}

impl Materials<'_, '_> {
    fn albedo(
        &self,
        images: &Assets<Image>,
        entity: Entity,
        cache: &mut HashMap<AssetId<Image>, Option<Vec3>>,
    ) -> Vec3 {
        let Ok((standard, layered, blend_layered, blend_standard)) = self.query.get(entity) else {
            return Vec3::splat(0.4);
        };
        let layered = layered.and_then(|m| self.layered.get(&m.0)).or_else(|| {
            blend_layered
                .and_then(|m| self.blend_layered.get(&m.0))
                .map(|m| &m.base)
        });
        let (base, texture) = if let Some(m) = layered {
            (
                &m.base,
                m.extension
                    .albedo_texture()
                    .or(m.base.base_color_texture.as_ref()),
            )
        } else if let Some(m) = standard.and_then(|m| self.standard.get(&m.0)).or_else(|| {
            blend_standard
                .and_then(|m| self.blend_standard.get(&m.0))
                .map(|m| &m.base)
        }) {
            (m, m.base_color_texture.as_ref())
        } else {
            return Vec3::splat(0.4);
        };
        let tint = Vec3::from_slice(&base.base_color.to_linear().to_f32_array_no_alpha());
        let texture = texture.and_then(|t| {
            *cache
                .entry(t.id())
                .or_insert_with(|| images.get(t).and_then(image_average))
        });
        (tint * texture.unwrap_or(Vec3::splat(0.4))).min(Vec3::splat(0.9))
    }
}

/// Mean linear colour of an 8-bit RGBA image, from about 4096 of its pixels.
fn image_average(image: &Image) -> Option<Vec3> {
    let data = image.data.as_ref()?;
    let srgb = match image.texture_descriptor.format {
        TextureFormat::Rgba8UnormSrgb => true,
        TextureFormat::Rgba8Unorm => false,
        _ => return None,
    };
    // level 0 only; the mip levels follow it
    let size = image.texture_descriptor.size;
    let pixels = (data.len() / 4).min((size.width * size.height) as usize);
    if pixels == 0 {
        return None;
    }
    let step = (pixels / 4096).max(1);
    let mut sum = Vec3::ZERO;
    let mut n = 0.0;
    for px in data[..pixels * 4].chunks_exact(4).step_by(step) {
        let c = if srgb {
            Color::srgb_u8(px[0], px[1], px[2]).to_linear()
        } else {
            LinearRgba::rgb(
                px[0] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[2] as f32 / 255.0,
            )
        };
        sum += Vec3::new(c.red, c.green, c.blue);
        n += 1.0;
    }
    Some(sum / n)
}

enum Task {
    Quick,
    /// Whether to bounce light off the volume as baked so far.
    Bricks(Vec<UVec3>, bool),
}

struct Job {
    task: Task,
    generation: u32,
    result: Arc<Mutex<Option<bool>>>,
    cancel: Arc<AtomicBool>,
    started: std::time::Instant,
}

#[derive(Resource, Default)]
struct Baker {
    job: Option<Job>,
    pool: Option<Arc<rayon::ThreadPool>>,
    entity: Option<Entity>,
    /// The volume's texture, kept while hidden so the bake survives GI off and report mode.
    image: Option<Handle<Image>>,
    hidden: bool,
    /// The volume's min, spacing and dims.
    layout: Option<(Vec3, Vec3, UVec3)>,
    serial: u32,
    quick_done: bool,
    /// Which pass is baking: after a lighting change the first ignores the old volume (its
    /// light is for the old lighting: day light would glow at night), each later one adds a
    /// bounce from the pass before.
    pass: u32,
    /// Bricks per axis, and the lighting generation each was last baked in (0: never).
    bricks: UVec3,
    baked: Vec<u32>,
    generation: u32,
    /// When every brick is due to go stale (the lighting or geometry changed).
    due: Option<f64>,
    geometry_version: u32,
    last: Option<(f32, f32, f32, f32, f32, u32, u32)>,
    albedo: HashMap<AssetId<Image>, Option<Vec3>>,
    scene_albedo: Option<Vec<Arc<Vec<Vec3>>>>,
    started: Option<std::time::Instant>,
}

#[allow(clippy::too_many_arguments)]
fn schedule(
    mut commands: Commands,
    time: Res<Time<Real>>,
    settings: Res<GiSettings>,
    suppressed: Res<GiSuppressed>,
    sun: Res<SunAngles>,
    geometry: Res<Geometry>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    materials: Materials,
    shared: Res<Shared>,
    mut images: ResMut<Assets<Image>>,
    mut volumes: Query<&mut IrradianceVolume>,
    mut baker: ResMut<Baker>,
) {
    let baker = &mut *baker;
    let now = time.elapsed_secs_f64();
    let intensity = SCALE * settings.strength;
    // off, or suppressed (report mode): hide the volume and pause, keeping the bake; a lighting change meanwhile
    // is caught on return
    if !settings.enabled || suppressed.0 {
        if let Some(job) = &baker.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(e) = baker.entity
            && !baker.hidden
        {
            commands.entity(e).remove::<IrradianceVolume>();
            baker.hidden = true;
        }
        return;
    }
    if baker.hidden {
        baker.hidden = false;
        if let (Some(e), Some(image)) = (baker.entity, &baker.image) {
            commands.entity(e).insert(IrradianceVolume {
                voxels: image.clone(),
                intensity,
                affects_lightmapped_meshes: true,
            });
        }
    }
    if let Some(mut volume) = baker.entity.and_then(|e| volumes.get_mut(e).ok())
        && volume.intensity != intensity
    {
        volume.intensity = intensity;
    }

    // the sun or sky settled after a change, or geometry arrived: everything goes stale
    let lighting = (
        sun.azimuth,
        sun.elevation,
        settings.sky,
        settings.spacing,
        settings.backfaces,
        settings.rays,
        settings.bounces,
    );
    if baker.last != Some(lighting) {
        if baker.last.is_some() {
            baker.due = Some(now + SUN_DELAY);
            if let Some(job) = &baker.job {
                job.cancel.store(true, Ordering::Relaxed);
            }
        }
        baker.last = Some(lighting);
    }
    if baker.geometry_version != geometry.version {
        baker.geometry_version = geometry.version;
        baker.due = Some(now + GEOMETRY_DELAY);
    }

    let finished = baker
        .job
        .as_ref()
        .and_then(|job| job.result.lock().unwrap().take());
    if let Some(ok) = finished
        && let Some(job) = baker.job.take()
        && ok
    {
        match job.task {
            Task::Quick => {
                baker.quick_done = true;
                info!(
                    "GI quick pass in {:.2} s",
                    job.started.elapsed().as_secs_f32()
                );
            }
            Task::Bricks(bricks, _) if job.generation == baker.generation => {
                for b in bricks {
                    let i = (b.x + baker.bricks.x * (b.y + baker.bricks.y * b.z)) as usize;
                    baker.baked[i] = job.generation;
                }
                if baker.baked.iter().all(|&g| g == baker.generation) {
                    let passes = settings.bounces + 1;
                    if baker.pass < passes {
                        baker.pass += 1;
                        baker.generation += 1;
                    } else if let Some(started) = baker.started.take() {
                        info!(
                            "GI fully baked ({passes} passes, {} rays) in {:.1} s",
                            settings.rays,
                            started.elapsed().as_secs_f32()
                        );
                    }
                }
            }
            Task::Bricks(..) => {}
        }
    }
    if baker.job.is_some() || geometry.zones.is_empty() {
        return;
    }

    if baker.due.is_some_and(|t| now >= t) {
        baker.due = None;
        baker.generation += 1;
        baker.pass = 1;
        baker.scene_albedo = None;
        baker.started = Some(std::time::Instant::now());
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for z in &geometry.zones {
            lo = lo.min(z.aabb.mins - 2.0);
            hi = hi.max(z.aabb.maxs + 2.0);
        }
        hi.y += HEADROOM;
        let extent = hi - lo;
        // the texture is (X, 2Y, 5Z) texels, each at most 2048
        let s = settings
            .spacing
            .max(extent.x / 2048.0)
            .max(extent.y / 1024.0)
            .max(extent.z / 409.0);
        let dims = (extent / s)
            .ceil()
            .as_uvec3()
            .clamp(UVec3::ONE, UVec3::new(2048, 1024, 409));
        let layout = (lo, extent / dims.as_vec3(), dims);
        if baker.layout != Some(layout) {
            baker.layout = Some(layout);
            baker.serial += 1;
            let volume = Volume::new(layout.0, layout.1, dims, baker.serial);
            let mut image = Image::new_uninit(
                volume.size(),
                TextureDimension::D3,
                TextureFormat::Rgba16Float,
                RenderAssetUsages::RENDER_WORLD,
            );
            image.sampler = ImageSampler::linear();
            let image = images.add(image);
            baker.image = Some(image.clone());
            let bundle = (
                LightProbe {
                    falloff: Vec3::splat(0.01),
                },
                IrradianceVolume {
                    voxels: image.clone(),
                    intensity,
                    affects_lightmapped_meshes: true,
                },
                volume.transform(),
            );
            info!(
                "GI volume: {}x{}x{} probes at {:.2} m, {} MB",
                dims.x,
                dims.y,
                dims.z,
                layout.1.x,
                volume.data.len() >> 20
            );
            *shared.0.volume.write().unwrap() = Some(volume);
            *shared.0.uploads.lock().unwrap() = Uploads {
                image: Some(image.id()),
                serial: baker.serial,
                boxes: Vec::new(),
            };
            match baker.entity {
                Some(e) => {
                    commands.entity(e).insert(bundle);
                }
                None => baker.entity = Some(commands.spawn(bundle).id()),
            }
            baker.quick_done = false;
            baker.bricks = (dims + BRICK - 1) / BRICK;
            baker.baked = vec![0; (baker.bricks.x * baker.bricks.y * baker.bricks.z) as usize];
        }
    }
    let Some((min, spacing, _)) = baker.layout else {
        return;
    };

    let task = if !baker.quick_done {
        Task::Quick
    } else {
        // stale bricks, nearest the camera first
        let cam = camera.translation();
        let size = spacing * BRICK as f32;
        let b = baker.bricks;
        let mut stale: Vec<(f32, UVec3)> = (0..baker.baked.len())
            .filter(|&i| baker.baked[i] != baker.generation)
            .map(|i| {
                let i = i as u32;
                let c = UVec3::new(i % b.x, (i / b.x) % b.y, i / (b.x * b.y));
                (cam.distance_squared(min + (c.as_vec3() + 0.5) * size), c)
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        stale.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let take = (JOB_PROBES / BRICK.pow(3)).max(1) as usize;
        Task::Bricks(
            stale.into_iter().take(take).map(|(_, c)| c).collect(),
            baker.pass > 1,
        )
    };

    let to_sun = Vec3::new(
        sun.elevation.cos() * sun.azimuth.cos(),
        sun.elevation.sin(),
        sun.elevation.cos() * sun.azimuth.sin(),
    );
    let height = to_sun.y.max(0.0);
    let airmass = 1.0 / height.max(0.05);
    let transmittance = (-Vec3::new(0.06, 0.1, 0.2) * airmass).exp();
    let raw = bevy::light::light_consts::lux::RAW_SUNLIGHT / std::f32::consts::PI;
    let sun_light = if to_sun.y > 0.0 {
        raw * transmittance
    } else {
        Vec3::ZERO
    };
    let sky = settings.sky * (0.15 * raw * height.sqrt() + 1.0);
    if baker.scene_albedo.is_none() {
        let albedo = geometry
            .zones
            .iter()
            .map(|z| {
                Arc::new(
                    z.slots
                        .iter()
                        .map(|&e| materials.albedo(&images, e, &mut baker.albedo))
                        .collect(),
                )
            })
            .collect();
        baker.scene_albedo = Some(albedo);
        let read = baker.albedo.values().filter(|a| a.is_some()).count();
        debug!(
            "GI albedo: {read} of {} textures readable",
            baker.albedo.len()
        );
    }
    let scene = Scene {
        zones: geometry.zones.clone(),
        albedo: baker.scene_albedo.clone().unwrap_or_default(),
        to_sun,
        sun: sun_light,
        horizon: sky * Vec3::new(1.0, 1.0, 1.05),
        zenith: sky * Vec3::new(0.6, 0.8, 1.2),
        max_backfaces: settings.backfaces,
        near: spacing.max_element(),
        range: 1.5 * spacing.length(),
        rays: settings.rays as usize,
    };
    let pool = baker
        .pool
        .get_or_insert_with(|| {
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            Arc::new(
                rayon::ThreadPoolBuilder::new()
                    .num_threads((threads / 2).max(1))
                    .build()
                    .unwrap(),
            )
        })
        .clone();
    let job = Job {
        task,
        generation: baker.generation,
        result: default(),
        cancel: default(),
        started: std::time::Instant::now(),
    };
    let (result, cancel, shared) = (job.result.clone(), job.cancel.clone(), shared.0.clone());
    let bricks = match &job.task {
        Task::Quick => None,
        Task::Bricks(b, bounce) => Some((b.clone(), *bounce)),
    };
    std::thread::spawn(move || {
        let boxes = pool.install(|| match &bricks {
            None => scene.quick(&shared, &cancel).map(|b| vec![b]),
            Some((bricks, bounce)) => scene.bricks(&shared, bricks, *bounce, &cancel),
        });
        if let Some(boxes) = &boxes {
            shared
                .uploads
                .lock()
                .unwrap()
                .boxes
                .extend_from_slice(boxes);
        }
        *result.lock().unwrap() = Some(boxes.is_some());
    });
    baker.job = Some(job);
}
