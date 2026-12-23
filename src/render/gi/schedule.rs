//! The bake scheduler: notices when the bake goes stale, lays out the volume (only bricks near surfaces), and runs one bake job at a time on a background thread, bricks nearest the camera first.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    light::{IrradianceVolume, LightProbe},
    prelude::*,
    render::render_resource::{TextureDimension, TextureFormat},
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};

use super::{
    GiProgress, GiSettings, GiSuppressed,
    albedo::{Materials, TextureCache},
    bake::Task,
    cache,
    geometry::{Geometry, occupancy},
    trace::Scene,
    volume::{BRICK, SCALE, Shared, SharedInner, Uploads, Volume},
};
use crate::render::sky::SunAngles;

/// Probes per brick job.
const JOB_PROBES: u32 = 40_000;
/// Margin around the geometry's bounds.
const MARGIN: f32 = 2.0;
/// Seconds of calm after the sun moves, or geometry arrives, before rebaking.
const SUN_DELAY: f64 = 0.3;
const GEOMETRY_DELAY: f64 = 2.0;

/// What the bake depends on besides geometry: any change rebakes everything.
#[derive(Clone, Copy, PartialEq)]
struct Inputs {
    sun: (f32, f32),
    sky: f32,
    spacing: f32,
    backfaces: f32,
    rays: u32,
    bounces: u32,
}

impl Inputs {
    fn new(sun: &SunAngles, settings: &GiSettings) -> Self {
        Self {
            sun: (sun.azimuth, sun.elevation),
            sky: settings.sky,
            spacing: settings.spacing,
            backfaces: settings.backfaces,
            rays: settings.rays,
            bounces: settings.bounces,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let floats = [
            self.sun.0,
            self.sun.1,
            self.sky,
            self.spacing,
            self.backfaces,
        ];
        let mut out: Vec<u8> = floats.iter().flat_map(|f| f.to_le_bytes()).collect();
        out.extend_from_slice(&self.rays.to_le_bytes());
        out.extend_from_slice(&self.bounces.to_le_bytes());
        out
    }
}

/// The probe grid: its corner, probe spacing, bricks per axis, and which bricks are kept (per brick, X fastest).
#[derive(Clone, PartialEq)]
struct Layout {
    min: Vec3,
    spacing: f32,
    bricks: UVec3,
    occupied: Arc<Vec<bool>>,
}

impl Layout {
    /// Covers all geometry at `spacing`, keeping the bricks near surfaces.
    fn fit(geometry: &Geometry, spacing: f32) -> Option<Self> {
        let (lo, hi) = geometry.bounds()?;
        let (min, extent) = (lo - MARGIN, hi - lo + 2.0 * MARGIN);
        let bricks = (extent / (spacing * BRICK as f32))
            .ceil()
            .as_uvec3()
            .max(UVec3::ONE);
        let occupied = occupancy(geometry, min, spacing, bricks, BRICK);
        Some(Self {
            min,
            spacing,
            bricks,
            occupied: Arc::new(occupied),
        })
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self
            .min
            .to_array()
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        out.extend_from_slice(&self.spacing.to_le_bytes());
        out.extend(self.bricks.to_array().iter().flat_map(|b| b.to_le_bytes()));
        // the kept bricks, as bits
        out.extend(self.occupied.chunks(8).map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |b, (i, &o)| b | (o as u8) << i)
        }));
        out
    }
}

/// Fit and decompress away from the frame loop. A changed input drops the task.
struct Prepared {
    layout: Layout,
    cached: Option<(Vec<u8>, Vec<bool>)>,
}

fn cache_key(inputs: Inputs, layout: &Layout) -> Vec<u8> {
    let mut parts = inputs.bytes();
    parts.extend(layout.bytes());
    cache::key(&parts)
}

struct Job {
    task: Arc<Task>,
    /// The lighting generation it bakes for.
    generation: u32,
    /// Set by the job's thread: whether it completed.
    done: Arc<Mutex<Option<bool>>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

#[derive(Resource, Default)]
pub(super) struct Baker {
    job: Option<Job>,
    preparing: Option<bevy::tasks::Task<Option<Prepared>>>,
    /// Reveal the first complete cache or coarse bake together.
    initial_upload: bool,
    pool: Option<Arc<rayon::ThreadPool>>,
    entity: Option<Entity>,
    layout: Option<Layout>,
    /// The last fitted layout, for the geometry version and spacing it was fitted to.
    fitted: Option<(u32, f32, Layout)>,
    /// The current volume's serial (see [`Volume::serial`]).
    serial: u32,
    quick_done: bool,
    /// Which pass is baking: after a lighting change the first ignores the old volume (its
    /// light is for the old lighting: day light would glow at night), each later one adds a
    /// bounce from the pass before.
    pass: u32,
    /// Per slot of the volume, its brick, and the lighting generation it was last baked in (0: never).
    list: Vec<UVec3>,
    baked: Vec<u32>,
    generation: u32,
    /// When every brick is due to go stale (the lighting or geometry changed).
    due: Option<f64>,
    geometry_version: u32,
    inputs: Option<Inputs>,
    textures: TextureCache,
    /// Per zone, its meshes' albedo; gathered again after each lighting change.
    albedo: Option<Vec<Arc<Vec<Vec3>>>>,
    /// When the full bake started; `None` once it's done.
    started: Option<Instant>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule(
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
    mut volumes: Query<(&mut IrradianceVolume, &mut Visibility)>,
    mut baker: ResMut<Baker>,
) {
    let baker = &mut *baker;
    let intensity = SCALE * settings.strength;
    let active = settings.enabled && !suppressed.0;
    if baker.initial_upload && baker.quick_done && shared.0.uploads.lock().unwrap().slots.is_empty()
    {
        baker.initial_upload = false;
    }
    // Hide the whole probe. Removing only IrradianceVolume leaves a LightProbe
    // that Bevy still assigns to clusters but can't extract.
    if let Some((mut volume, mut visibility)) = baker.entity.and_then(|e| volumes.get_mut(e).ok()) {
        visibility.set_if_neq(if active && !baker.initial_upload {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        if volume.intensity != intensity {
            volume.intensity = intensity;
        }
    }
    if !active {
        baker.cancel();
        return;
    }

    let now = time.elapsed_secs_f64();
    baker.watch(now, Inputs::new(&sun, &settings), geometry.version);
    baker.collect(&settings, &shared.0);
    if baker.job.is_some() || geometry.zones.is_empty() {
        return;
    }
    if baker.due.is_some_and(|t| now >= t) {
        let Some(prepared) = baker.prepare(&geometry) else {
            return;
        };
        baker.restart(
            prepared,
            &settings,
            intensity,
            &mut commands,
            &mut images,
            &shared.0,
        );
    }
    if baker.initial_upload && baker.quick_done {
        return;
    }
    let Some(layout) = baker.layout.clone() else {
        return;
    };
    let Some(task) = baker.next_task(&layout, camera.translation()) else {
        return;
    };
    let albedo = baker.albedo(&geometry, &materials, &images);
    let scene = Scene::new(
        geometry.zones.clone(),
        albedo,
        *sun,
        &settings,
        Vec3::splat(layout.spacing),
    );
    baker.start(task, scene, shared.0.clone());
}

/// How far the full bake is, across all its passes.
pub(super) fn progress(
    baker: Res<Baker>,
    settings: Res<GiSettings>,
    suppressed: Res<GiSuppressed>,
    mut progress: ResMut<GiProgress>,
) {
    let baking = settings.enabled && !suppressed.0 && baker.started.is_some();
    let value = baking.then(|| baker.progress(settings.bounces + 1));
    progress.set_if_neq(GiProgress(value));
}

impl Baker {
    fn progress(&self, passes: u32) -> f32 {
        if !self.quick_done || self.baked.is_empty() {
            return 0.0;
        }
        let done = self.baked.iter().filter(|&&g| g == self.generation).count();
        let pass = (self.pass.max(1) - 1) as f32 + done as f32 / self.baked.len() as f32;
        (pass / passes as f32).min(1.0)
    }

    fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Schedules a rebake once the inputs settle after a change, or geometry arrives.
    fn watch(&mut self, now: f64, inputs: Inputs, geometry_version: u32) {
        if self.inputs != Some(inputs) {
            if self.inputs.is_some() {
                self.due = Some(now + SUN_DELAY);
                self.cancel();
                cache::delete();
            }
            self.preparing = None;
            self.inputs = Some(inputs);
        }
        if self.geometry_version != geometry_version {
            self.preparing = None;
            self.geometry_version = geometry_version;
            self.due = Some(now + GEOMETRY_DELAY);
        }
    }

    /// Takes the finished job's result: marks its bricks baked, moving on to the next pass when all are, and saves
    /// the bake once the last pass is done.
    fn collect(&mut self, settings: &GiSettings, shared: &SharedInner) {
        let done = self
            .job
            .as_ref()
            .and_then(|job| job.done.lock().unwrap().take());
        let Some(ok) = done else {
            return;
        };
        let Some(job) = self.job.take().filter(|_| ok) else {
            return;
        };
        match &*job.task {
            Task::Quick => {
                self.quick_done = true;
                info!(
                    "GI quick pass in {:.2} s",
                    job.started.elapsed().as_secs_f32()
                );
            }
            Task::Bricks(slots, _) if job.generation == self.generation => {
                for &s in slots {
                    self.baked[s as usize] = job.generation;
                }
                if self.baked.iter().all(|&g| g == self.generation) {
                    let passes = settings.bounces + 1;
                    if self.pass < passes {
                        self.pass += 1;
                        self.generation += 1;
                    } else if let Some(started) = self.started.take() {
                        info!(
                            "GI fully baked ({passes} passes, {} rays) in {:.1} s",
                            settings.rays,
                            started.elapsed().as_secs_f32()
                        );
                        if let (Some(inputs), Some(layout)) = (self.inputs, &self.layout)
                            && let Some(volume) = &*shared.volume.read().unwrap()
                        {
                            let (data, valid) = volume.contents();
                            cache::save(cache_key(inputs, layout), data, valid);
                        }
                    }
                }
            }
            Task::Bricks(..) => {}
        }
    }

    /// Poll once per frame after the geometry and lighting have settled.
    fn prepare(&mut self, geometry: &Geometry) -> Option<Prepared> {
        let inputs = self.inputs?;
        let task = self.preparing.get_or_insert_with(|| {
            let fitted = self
                .fitted
                .as_ref()
                .filter(|(version, spacing, _)| {
                    *version == geometry.version && *spacing == inputs.spacing
                })
                .map(|(_, _, layout)| layout.clone());
            let geometry = geometry.clone();
            AsyncComputeTaskPool::get().spawn(async move {
                let started = Instant::now();
                let layout = fitted.or_else(|| Layout::fit(&geometry, inputs.spacing))?;
                let cached = cache::load(&cache_key(inputs, &layout));
                debug!("GI prepared in {:.2} s", started.elapsed().as_secs_f32());
                Some(Prepared { layout, cached })
            })
        });
        let result = check_ready(task)?;
        self.preparing = None;
        self.due = None;
        let prepared = result?;
        self.fitted = Some((geometry.version, inputs.spacing, prepared.layout.clone()));
        Some(prepared)
    }

    /// Starts a full bake: every brick goes stale, and the volume is replaced if the geometry or spacing moved it.
    fn restart(
        &mut self,
        prepared: Prepared,
        settings: &GiSettings,
        intensity: f32,
        commands: &mut Commands,
        images: &mut Assets<Image>,
        shared: &SharedInner,
    ) {
        self.generation += 1;
        self.pass = 1;
        self.albedo = None;
        self.started = Some(Instant::now());
        let Prepared { layout, cached } = prepared;
        if self.layout.as_ref() != Some(&layout) {
            self.replace_volume(layout, intensity, commands, images, shared);
        }
        let Some((data, valid)) = cached else {
            return;
        };
        let mut guard = shared.volume.write().unwrap();
        let Some(volume) = guard.as_mut().filter(|v| v.serial == self.serial) else {
            return;
        };
        if !volume.restore(data, valid) {
            return;
        }
        let len = volume.len() as u32;
        drop(guard);
        shared.uploads.lock().unwrap().slots.extend(0..len);
        self.initial_upload = true;
        self.quick_done = true;
        self.pass = settings.bounces + 1;
        self.baked.fill(self.generation);
        self.started = None;
        info!("GI loaded from the cache");
    }

    fn replace_volume(
        &mut self,
        layout: Layout,
        intensity: f32,
        commands: &mut Commands,
        images: &mut Assets<Image>,
        shared: &SharedInner,
    ) {
        self.serial += 1;
        let Some(volume) = Volume::new(
            layout.min,
            Vec3::splat(layout.spacing),
            layout.bricks,
            &layout.occupied,
            self.serial,
        ) else {
            warn!(
                "GI volume at {:.2} m doesn't fit in a texture",
                layout.spacing
            );
            return;
        };
        let (dims, spacing) = (volume.dims(), layout.spacing);
        self.layout = Some(layout);
        let mut image = Image::new_uninit(
            volume.size(),
            TextureDimension::D3,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        let image = images.add(image);
        let bundle = (
            Visibility::Hidden,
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
            "GI volume: {}x{}x{} probes at {spacing:.2} m, {} of {} bricks kept ({} probes), {} MB",
            dims.x,
            dims.y,
            dims.z,
            volume.len(),
            volume.bricks.element_product(),
            volume.len() * BRICK.pow(3) as usize,
            volume.bytes() >> 20
        );
        self.list = volume.list.clone();
        self.baked = vec![0; volume.len()];
        *shared.volume.write().unwrap() = Some(volume);
        *shared.uploads.lock().unwrap() = Uploads {
            image: Some(image.id()),
            serial: self.serial,
            index: true,
            slots: Vec::new(),
        };
        match self.entity {
            Some(e) => {
                commands.entity(e).insert(bundle);
            }
            None => self.entity = Some(commands.spawn(bundle).id()),
        }
        self.initial_upload = true;
        self.quick_done = false;
    }

    /// The quick pass, then the stale bricks nearest the camera; `None` when all are baked.
    fn next_task(&self, layout: &Layout, camera: Vec3) -> Option<Task> {
        if !self.quick_done {
            return Some(Task::Quick);
        }
        let size = layout.spacing * BRICK as f32;
        let mut stale: Vec<(f32, u32)> = (0..self.baked.len())
            .filter(|&i| self.baked[i] != self.generation)
            .map(|i| {
                let centre = layout.min + (self.list[i].as_vec3() + 0.5) * size;
                (camera.distance_squared(centre), i as u32)
            })
            .collect();
        if stale.is_empty() {
            return None;
        }
        stale.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let take = (JOB_PROBES / BRICK.pow(3)).max(1) as usize;
        Some(Task::Bricks(
            stale.into_iter().take(take).map(|(_, s)| s).collect(),
            self.pass > 1,
        ))
    }

    /// Every zone's mesh albedos, read once per full bake.
    fn albedo(
        &mut self,
        geometry: &Geometry,
        materials: &Materials,
        images: &Assets<Image>,
    ) -> Vec<Arc<Vec<Vec3>>> {
        if let Some(albedo) = &self.albedo {
            return albedo.clone();
        }
        let albedo: Vec<_> = geometry
            .zones
            .iter()
            .map(|z| {
                Arc::new(
                    z.slots
                        .iter()
                        .map(|&e| materials.albedo(images, e, &mut self.textures))
                        .collect(),
                )
            })
            .collect();
        let read = self.textures.values().filter(|a| a.is_some()).count();
        debug!(
            "GI albedo: {read} of {} textures readable",
            self.textures.len()
        );
        self.albedo = Some(albedo.clone());
        albedo
    }

    /// Runs `task` on a background thread, on the bake pool (half the CPU's threads).
    fn start(&mut self, task: Task, scene: Scene, shared: Arc<SharedInner>) {
        let pool = self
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
            task: Arc::new(task),
            generation: self.generation,
            done: default(),
            cancel: default(),
            started: Instant::now(),
        };
        let (task, done, cancel) = (job.task.clone(), job.done.clone(), job.cancel.clone());
        std::thread::spawn(move || {
            let ok = pool.install(|| task.run(&scene, &shared, &cancel));
            *done.lock().unwrap() = Some(ok);
        });
        self.job = Some(job);
    }
}
