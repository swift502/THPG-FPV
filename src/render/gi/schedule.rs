//! Rebuild the atlas when geometry changes. Keep the last image
//! for other rebakes and publish only completed work for current inputs.
//! Report replay reads its archive without changing the live cache.

use super::{
    GiProgress, GiSettings, GiSuppressed,
    albedo::{Materials, TextureCache},
    atlas::{Atlas, MappedMeshes, WIDTH},
    bake::{Control, Gpu},
    cache,
    geometry::Geometry,
};
use crate::render::sky::SunAngles;
use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    pbr::MapLightmap,
    prelude::*,
    render::{
        Extract,
        renderer::{RenderDevice, RenderQueue},
    },
};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, atomic::Ordering},
    thread::JoinHandle,
    time::Instant,
};

#[derive(Clone, Copy, PartialEq)]
struct Inputs {
    azimuth: f32,
    elevation: f32,
    rays: u32,
    denoise_passes: u32,
    emissive_strength: f32,
}

impl Inputs {
    fn new(sun: &SunAngles, settings: &GiSettings) -> Self {
        Self {
            azimuth: sun.azimuth,
            elevation: sun.elevation,
            rays: settings.rays,
            denoise_passes: settings.denoise_passes,
            emissive_strength: settings.emissive_strength,
        }
    }

    fn words(self, height: u32, checksum: u32) -> [u32; 8] {
        [
            self.azimuth.to_bits(),
            self.elevation.to_bits(),
            self.rays,
            self.denoise_passes,
            self.emissive_strength.to_bits(),
            WIDTH,
            height,
            checksum,
        ]
    }

    fn key(self, atlas: &Atlas) -> Vec<u8> {
        cache::key(bytemuck::cast_slice(
            &self.words(atlas.height, atlas.checksum),
        ))
    }

    #[cfg(feature = "dev")]
    fn from_words(words: &[u32]) -> Option<Self> {
        let &[a, e, rays, denoise_passes, strength, WIDTH, _, _] = words else {
            return None;
        };
        let azimuth = f32::from_bits(a);
        let elevation = f32::from_bits(e);
        let emissive_strength = f32::from_bits(strength);
        (azimuth.is_finite()
            && elevation.is_finite()
            && (0.0..=super::MAX_EMISSIVE_STRENGTH).contains(&emissive_strength)
            && super::GI_RAYS.contains(&rays)
            && (1..=super::MAX_DENOISE_PASSES).contains(&denoise_passes))
        .then_some(Self {
            azimuth,
            elevation,
            rays,
            denoise_passes,
            emissive_strength,
        })
    }
}

struct Job {
    work: Arc<Control>,
    thread: JoinHandle<Result<Finished, String>>,
}

struct Finished {
    pixels: Vec<u8>,
    save: Option<Vec<u8>>,
}

#[derive(Resource, Default)]
pub(crate) struct Baker {
    gpu: OnceLock<Gpu>,
    inputs: Option<Inputs>,
    version: u32,
    due: Option<f64>,
    textures: TextureCache,
    preparing: Option<JoinHandle<Result<(Atlas, MappedMeshes), String>>>,
    atlas: Option<Arc<Atlas>>,
    pending: MappedMeshes,
    job: Option<Job>,
    saving: Option<JoinHandle<()>>,
    image: Option<Handle<Image>>,
    complete: bool,
    invalidate: bool,
    replay: Option<PathBuf>,
}

pub(super) fn extract(
    baker: Extract<Res<Baker>>,
    settings: Extract<Res<GiSettings>>,
    suppressed: Extract<Res<GiSuppressed>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut map: ResMut<MapLightmap>,
) {
    baker
        .gpu
        .get_or_init(|| Gpu(device.wgpu_device().clone(), queue.clone()));
    map.0 = if settings.enabled && !suppressed.0 {
        baker.image.as_ref().map(Handle::id)
    } else {
        None
    };
}

impl Baker {
    #[cfg(feature = "dev")]
    pub(crate) fn replay(
        &mut self,
        path: &std::path::Path,
        settings: &mut GiSettings,
        sun: &mut SunAngles,
    ) -> bool {
        let Some(saved) = cache::inputs(path).and_then(|words| Inputs::from_words(&words)) else {
            return false;
        };
        if std::env::var_os("THPG_SUN").is_none() {
            *sun = SunAngles {
                azimuth: saved.azimuth,
                elevation: saved.elevation,
            };
        }
        settings.enabled = true;
        settings.rays = saved.rays;
        settings.denoise_passes = saved.denoise_passes;
        settings.emissive_strength = saved.emissive_strength;
        self.replay = Some(path.to_owned());
        true
    }

    #[cfg(feature = "dev")]
    pub(crate) fn waiting_for_replay(&self) -> bool {
        self.replay.is_some() && (self.version == 0 || self.due.is_some() || self.job.is_some())
    }

    #[cfg(feature = "dev")]
    pub(crate) fn archive(
        &mut self,
        sun: &SunAngles,
        settings: &GiSettings,
    ) -> std::io::Result<Option<String>> {
        let inputs = Inputs::new(sun, settings);
        if !self.complete || !settings.enabled || self.inputs != Some(inputs) {
            return Ok(None);
        }
        let Some(atlas) = &self.atlas else {
            return Ok(None);
        };
        if let Some(saving) = self.saving.take() {
            let _ = saving.join();
        }
        cache::archive(&cache::path(), &crate::paths::reports(), &inputs.key(atlas)).map(Some)
    }

    fn start(&mut self, sun: SunAngles, inputs: Inputs, atlas: Arc<Atlas>, gpu: Gpu) {
        let work = Arc::new(Control::default());
        let control = work.clone();
        let replay = self.replay.clone();
        let thread = std::thread::spawn(move || {
            let start = Instant::now();
            let key = inputs.key(&atlas);
            let path = replay.clone().unwrap_or_else(cache::path);
            if let Some(pixels) =
                cache::load(&path, &key, WIDTH as usize * atlas.height as usize * 8)
            {
                info!(
                    "GI lightmap loaded in {:.2} s",
                    start.elapsed().as_secs_f32()
                );
                return Ok(Finished { pixels, save: None });
            }
            if replay.is_some() {
                return Err("Incompatible report lightmap, capturing without GI".into());
            }
            if control.cancel.load(Ordering::Relaxed) {
                return Err("GI cancelled".into());
            }
            let pixels = gpu.bake(
                &atlas,
                sun.to_sun(),
                inputs.rays,
                inputs.denoise_passes,
                inputs.emissive_strength,
                &control,
            )?;
            info!("GI fully baked in {:.1} s", start.elapsed().as_secs_f32());
            Ok(Finished {
                save: Some(pixels.clone()),
                pixels,
            })
        });
        self.job = Some(Job { thread, work });
    }

    fn publish(&mut self, finished: Finished, images: &mut Assets<Image>) {
        let atlas = self.atlas.as_ref().unwrap();
        let mut image = Image::new(
            wgpu::Extent3d {
                width: WIDTH,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
            wgpu::TextureDimension::D2,
            finished.pixels,
            wgpu::TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        self.image = Some(images.add(image));
        self.complete = true;
        if let Some(data) = finished.save {
            self.saving = Some(cache::save(self.inputs.unwrap().key(atlas), data));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule(
    mut commands: Commands,
    time: Res<Time<Real>>,
    settings: Res<GiSettings>,
    suppressed: Res<GiSuppressed>,
    sun: Res<SunAngles>,
    geometry: Res<Geometry>,
    emissive: Res<super::EmissiveMaterials>,
    no_occlusion: Res<super::NoGiOcclusion>,
    materials: Materials,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut baker: ResMut<Baker>,
    mut progress: ResMut<GiProgress>,
) {
    let b = &mut *baker;
    let active = settings.enabled && !suppressed.0;
    let now = time.elapsed_secs_f64();
    let inputs = Inputs::new(&sun, &settings);
    let value = if active {
        b.job
            .as_ref()
            .zip(b.atlas.as_ref())
            .map(|(job, a)| job.work.done.load(Ordering::Relaxed) as f32 / a.tiles() as f32)
            .or_else(|| (b.preparing.is_some() || !b.pending.is_empty()).then_some(0.0))
    } else {
        None
    };
    progress.set_if_neq(GiProgress { fraction: value });
    // Both material tags can change which triangles enter the ray scene.
    if geometry.version != b.version || emissive.is_changed() || no_occlusion.is_changed() {
        b.version = geometry.version;
        b.due = Some(now + 2.0);
        b.atlas = None;
        b.pending.clear();
        b.image = None;
        b.complete = false;
        b.preparing = None;
    }
    if b.inputs != Some(inputs) {
        if b.inputs.is_some() {
            b.due = Some(b.due.unwrap_or(now).max(now + 0.3));
            b.invalidate = b.replay.is_none();
        }
        b.inputs = Some(inputs);
        b.complete = false;
    }
    if let Some(job) = &b.job {
        job.work.paused.store(!active, Ordering::Relaxed);
        if b.due.is_some() {
            job.work.cancel.store(true, Ordering::Relaxed);
        }
        if !job.thread.is_finished() {
            return;
        }
        let result = b.job.take().unwrap().thread.join();
        if b.due.is_none() {
            match result {
                Ok(Ok(finished)) => b.publish(finished, &mut images),
                Ok(Err(message)) => warn!("{message}"),
                Err(_) => error!("Lightmap worker failed"),
            }
        }
    }
    if !active || geometry.version == 0 || b.due.is_none_or(|t| now < t) {
        return;
    }
    let Some(gpu) = b.gpu.get().cloned() else {
        return;
    };
    if b.atlas.is_none() {
        let Some(preparing) = &b.preparing else {
            let Some(surfaces) = geometry.snapshot(
                &meshes,
                &materials,
                &images,
                &mut b.textures,
                &emissive,
                &no_occlusion,
            ) else {
                return;
            };
            let limit = gpu.0.limits().max_texture_dimension_2d;
            b.preparing = Some(std::thread::spawn(move || Atlas::build(surfaces, limit)));
            return;
        };
        if !preparing.is_finished() {
            return;
        }
        match b.preparing.take().unwrap().join() {
            Ok(Ok((atlas, meshes))) => {
                b.atlas = Some(Arc::new(atlas));
                b.pending = meshes;
            }
            result => {
                if let Ok(Err(msg)) = result {
                    warn!("{msg}")
                } else {
                    error!("Lightmap layout failed")
                }
                b.due = None;
                return;
            }
        }
    }
    // Avoid uploading the entire world's vertex buffers in one frame.
    for _ in 0..512 {
        let Some((entity, mesh)) = b.pending.pop() else {
            break;
        };
        commands.entity(entity).insert(Mesh3d(meshes.add(mesh)));
    }
    if !b.pending.is_empty() || b.saving.as_ref().is_some_and(|s| !s.is_finished()) {
        return;
    }
    if std::mem::take(&mut b.invalidate) {
        cache::delete();
    }
    b.due = None;
    let atlas = b.atlas.clone().unwrap();
    b.start(*sun, inputs, atlas, gpu);
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;

    #[test]
    fn lightmap_keys_replay_each_preset() {
        let mut inputs = Inputs::new(&SunAngles::DEFAULT, &GiSettings::default());
        for rays in crate::render::gi::GI_RAYS {
            inputs.rays = rays;
            for passes in 1..=crate::render::gi::MAX_DENOISE_PASSES {
                inputs.denoise_passes = passes;
                let saved = Inputs::from_words(&inputs.words(7296, 123)).unwrap();
                assert_eq!((saved.rays, saved.denoise_passes), (rays, passes));
            }
        }
        let original = inputs.words(7296, 123);
        inputs.emissive_strength = 7500.0;
        let words = inputs.words(7296, 123);
        assert_ne!(original, words);
        assert_eq!(
            Inputs::from_words(&words).unwrap().emissive_strength,
            7500.0
        );
        inputs.rays = 0;
        assert!(Inputs::from_words(&inputs.words(7296, 123)).is_none());
    }
}
