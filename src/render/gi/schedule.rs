//! When to bake: once the map has loaded and settled, and again when the sun, the GI settings, the material tags or the
//! placed lights change. The atlas is laid out again only when the ray scene changes; other rebakes keep the last image
//! until the new one is done.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Instant,
};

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

use super::{
    GiProgress, GiSettings, GiSuppressed, LightsHeld,
    albedo::TextureMeans,
    atlas::{Atlas, MappedMeshes, WIDTH},
    bake::{Control, Gpu},
    cache,
    geometry::RayScene,
    inputs::{GpuLight, Inputs, gpu_lights},
};
use crate::{render::sky::SunAngles, world::lights::Lights};

/// A changed ray scene, and changed inputs, wait this long for more changes, seconds.
const SCENE_DELAY: f64 = 2.0;
const INPUT_DELAY: f64 = 0.3;
/// Meshes with new lightmap UVs uploaded per frame: the whole world's at once would stall it.
const MESHES_PER_FRAME: usize = 512;

#[derive(Resource, Default)]
pub struct Baker {
    /// The render device, once extraction has seen it.
    gpu: OnceLock<Gpu>,
    textures: TextureMeans,
    inputs: Option<Inputs>,
    /// The placed lights to bake, as of when they were last not being edited.
    lights: Arc<[GpuLight]>,
    /// When the next bake may start (real time), if one is needed.
    due: Option<f64>,
    layout: Layout,
    job: Option<Job>,
    /// The finished lightmap.
    image: Option<Handle<Image>>,
    /// What `image` was baked for.
    baked: Option<Baked>,
    saving: Option<JoinHandle<()>>,
    /// The cache is of earlier inputs: the next bake deletes it.
    outdated_cache: bool,
    /// A report's archived bake, shown instead of baking. It never touches the live cache.
    replay: Option<PathBuf>,
}

/// The atlas's way from the ray scene to the map's meshes.
#[derive(Default)]
enum Layout {
    #[default]
    None,
    Building(JoinHandle<Result<(Atlas, MappedMeshes), String>>),
    /// Meshes left to give their lightmap UVs.
    Uploading(Arc<Atlas>, MappedMeshes),
    Ready(Arc<Atlas>),
}

struct Baked {
    atlas: Arc<Atlas>,
    inputs: Inputs,
}

/// A bake, or the loading of a saved one.
struct Job {
    bake: Baked,
    control: Arc<Control>,
    /// Reading the saved bake; cleared if it turns out not to match.
    loading: Arc<AtomicBool>,
    thread: JoinHandle<Result<Finished, String>>,
}

struct Finished {
    pixels: Vec<u8>,
    /// A copy to write to the cache, unless it came from there.
    save: Option<Vec<u8>>,
}

/// Gives the renderer the lightmap, and the baker the render device.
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

pub(super) fn schedule(
    mut commands: Commands,
    time: Res<Time<Real>>,
    settings: Res<GiSettings>,
    suppressed: Res<GiSuppressed>,
    sun: Res<SunAngles>,
    lights: Res<Lights>,
    held: Res<LightsHeld>,
    scene: RayScene,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut baker: ResMut<Baker>,
    mut progress: ResMut<GiProgress>,
) {
    let baker = &mut *baker;
    let active = settings.enabled && !suppressed.0;
    let now = time.elapsed_secs_f64();
    // a save goes on with GI off too, and no job starts until it ends
    let saving = baker.saving();
    progress.set_if_neq(GiProgress {
        fraction: if saving {
            Some(1.0)
        } else if active {
            baker.progress()
        } else {
            None
        },
        loading: !saving && baker.loading(),
        saving,
    });
    if scene.is_changed() {
        baker.layout = Layout::None;
        baker.image = None;
        baker.baked = None;
        baker.due = Some(now + SCENE_DELAY);
    }
    if !held.0 && (lights.is_changed() || held.is_changed()) {
        baker.lights = gpu_lights(&lights.0);
    }
    let inputs = Inputs::new(*sun, &settings, baker.lights.clone());
    baker.set_inputs(inputs.clone(), now);
    baker.poll_job(active, &mut images);
    if baker.job.is_some() || !active || scene.is_empty() || baker.due.is_none_or(|due| now < due) {
        return;
    }
    let Some(gpu) = baker.gpu.get().cloned() else {
        return;
    };
    let limit = gpu.0.limits().max_texture_dimension_2d;
    let Some(atlas) = baker.lay_out(limit, &scene, &images, &mut meshes, &mut commands) else {
        return;
    };
    if baker.saving() {
        return;
    }
    if std::mem::take(&mut baker.outdated_cache) {
        cache::delete();
    }
    baker.due = None;
    baker.start(Baked { atlas, inputs }, gpu);
}

impl Baker {
    /// How far the bake is, 0..1.
    fn progress(&self) -> Option<f32> {
        match (&self.job, &self.layout) {
            (Some(job), _) => {
                let done = job.control.done.load(Ordering::Relaxed);
                Some(done as f32 / job.bake.atlas.tiles() as f32)
            }
            (None, Layout::Building(_) | Layout::Uploading(..)) => Some(0.0),
            _ => None,
        }
    }

    /// Whether the progress is that of loading a saved bake rather than of baking.
    fn loading(&self) -> bool {
        match &self.job {
            Some(job) => job.loading.load(Ordering::Relaxed),
            None => !self.outdated_cache && self.cache_path().is_file(),
        }
    }

    /// Whether the cache is being written.
    fn saving(&self) -> bool {
        self.saving.as_ref().is_some_and(|s| !s.is_finished())
    }

    fn cache_path(&self) -> PathBuf {
        self.replay.clone().unwrap_or_else(cache::path)
    }

    /// Changed inputs need another bake.
    fn set_inputs(&mut self, inputs: Inputs, now: f64) {
        if self.inputs.as_ref() != Some(&inputs) && self.inputs.replace(inputs).is_some() {
            self.due = Some(self.due.unwrap_or(now).max(now + INPUT_DELAY));
            self.baked = None;
            self.outdated_cache = self.replay.is_none();
        }
    }

    /// Pauses the running job while GI is off, cancels it if another bake is due, and publishes it when done.
    fn poll_job(&mut self, active: bool, images: &mut Assets<Image>) {
        let Some(job) = &self.job else { return };
        job.control.paused.store(!active, Ordering::Relaxed);
        if self.due.is_some() {
            job.control.cancel.store(true, Ordering::Relaxed);
        }
        if !job.thread.is_finished() {
            return;
        }
        let Some(Job { bake, thread, .. }) = self.job.take() else {
            return;
        };
        let result = thread.join();
        if self.due.is_some() {
            return;
        }
        match result {
            Ok(Ok(finished)) => self.publish(bake, finished, images),
            Ok(Err(message)) => warn!("{message}"),
            Err(_) => error!("Lightmap worker failed"),
        }
    }

    fn publish(&mut self, bake: Baked, finished: Finished, images: &mut Assets<Image>) {
        let mut image = Image::new(
            wgpu::Extent3d {
                width: WIDTH,
                height: bake.atlas.height,
                depth_or_array_layers: 1,
            },
            wgpu::TextureDimension::D2,
            finished.pixels,
            wgpu::TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        self.image = Some(images.add(image));
        if let Some(pixels) = finished.save {
            let key = cache::key(&bake.inputs.key(&bake.atlas));
            self.saving = Some(cache::save(key, pixels));
        }
        self.baked = Some(bake);
    }

    /// Takes the layout a step further each frame. Returns the atlas once every mesh has its UVs.
    fn lay_out(
        &mut self,
        limit: u32,
        scene: &RayScene,
        images: &Assets<Image>,
        meshes: &mut Assets<Mesh>,
        commands: &mut Commands,
    ) -> Option<Arc<Atlas>> {
        self.layout = match std::mem::take(&mut self.layout) {
            Layout::None => match scene.snapshot(meshes, images, &mut self.textures) {
                Some(surfaces) => {
                    Layout::Building(std::thread::spawn(move || Atlas::build(surfaces, limit)))
                }
                None => Layout::None,
            },
            Layout::Building(thread) if !thread.is_finished() => Layout::Building(thread),
            Layout::Building(thread) => match thread.join() {
                Ok(Ok((atlas, mapped))) => Layout::Uploading(Arc::new(atlas), mapped),
                failed => {
                    match failed {
                        Ok(Err(message)) => warn!("{message}"),
                        _ => error!("Lightmap layout failed"),
                    }
                    self.due = None;
                    Layout::None
                }
            },
            Layout::Uploading(atlas, mut mapped) => {
                let rest = mapped.len().saturating_sub(MESHES_PER_FRAME);
                for (entity, mesh) in mapped.drain(rest..) {
                    commands.entity(entity).insert(Mesh3d(meshes.add(mesh)));
                }
                if mapped.is_empty() {
                    Layout::Ready(atlas)
                } else {
                    Layout::Uploading(atlas, mapped)
                }
            }
            ready @ Layout::Ready(_) => ready,
        };
        match &self.layout {
            Layout::Ready(atlas) => Some(atlas.clone()),
            _ => None,
        }
    }

    /// Loads the saved bake on a thread, or bakes if none matches.
    fn start(&mut self, bake: Baked, gpu: Gpu) {
        let control = Arc::new(Control::default());
        let replay = self.replay.is_some();
        let path = self.cache_path();
        let loading = Arc::new(AtomicBool::new(path.is_file()));
        let (atlas, inputs) = (bake.atlas.clone(), bake.inputs.clone());
        let thread = std::thread::spawn({
            let control = control.clone();
            let loading = loading.clone();
            move || {
                let start = Instant::now();
                let key = cache::key(&inputs.key(&atlas));
                if let Some(pixels) = cache::load(&path, &key, atlas.bytes()) {
                    info!(
                        "GI lightmap loaded in {:.2} s",
                        start.elapsed().as_secs_f32()
                    );
                    return Ok(Finished { pixels, save: None });
                }
                loading.store(false, Ordering::Relaxed);
                if replay {
                    return Err("Incompatible report lightmap, capturing without GI".into());
                }
                let pixels = gpu.bake(&atlas, &inputs, &control)?;
                info!("GI fully baked in {:.1} s", start.elapsed().as_secs_f32());
                Ok(Finished {
                    save: Some(pixels.clone()),
                    pixels,
                })
            }
        });
        self.job = Some(Job {
            bake,
            control,
            loading,
            thread,
        });
    }
}

/// Reports keep the bake they were made with (`archive`), and a screenshot run shows it again (`replay`).
impl Baker {
    /// Shows the bake at `path`, with its sun (unless `THPG_SUN` is set) and settings.
    pub fn replay(&mut self, path: &Path, settings: &mut GiSettings, sun: &mut SunAngles) -> bool {
        let Some(saved) = cache::inputs(path).and_then(|key| key.inputs()) else {
            return false;
        };
        if !crate::env::is_set("THPG_SUN") {
            *sun = saved.sun;
        }
        *settings = GiSettings {
            enabled: true,
            rays: saved.rays,
        };
        self.replay = Some(path.to_owned());
        self.due = Some(0.0);
        true
    }

    pub fn waiting_for_replay(&self) -> bool {
        self.replay.is_some() && (self.due.is_some() || self.job.is_some())
    }

    /// Copies the lightmap on screen into the reports. `None`: there is none for the current inputs.
    pub fn archive(&mut self, settings: &GiSettings) -> std::io::Result<Option<String>> {
        let Some(bake) = self.baked.as_ref().filter(|_| settings.enabled) else {
            return Ok(None);
        };
        if let Some(saving) = self.saving.take() {
            let _ = saving.join();
        }
        let key = cache::key(&bake.inputs.key(&bake.atlas));
        cache::archive(&cache::path(), &crate::paths::reports(), &key).map(Some)
    }
}
