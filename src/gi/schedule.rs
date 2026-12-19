//! The bake scheduler: notices when the bake goes stale, lays out the volume, and runs one bake job at a time on a
//! background thread, bricks nearest the camera first.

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
};

use super::{
    GiProgress, GiSettings, GiSuppressed,
    albedo::{Materials, TextureCache},
    bake::{BRICK, Task},
    geometry::Geometry,
    trace::Scene,
    volume::{SCALE, Shared, SharedInner, Uploads, Volume},
};
use crate::sky::SunAngles;

/// Probes per brick job.
const JOB_PROBES: u32 = 40_000;
/// Headroom above the highest geometry, so flying high stays lit.
const HEADROOM: f32 = 40.0;
/// Margin around the geometry's bounds.
const MARGIN: f32 = 2.0;
/// Most probes per axis: the texture is (X, 2Y, 5Z) texels, each at most 2048.
const MAX_DIMS: UVec3 = UVec3::new(2048, 1024, 409);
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
}

/// The probe grid: its corner, probe spacing and probes per axis.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    min: Vec3,
    spacing: Vec3,
    dims: UVec3,
}

impl Layout {
    /// Covers all geometry, at `spacing` or coarser if the texture would get too large.
    fn fit(geometry: &Geometry, spacing: f32) -> Self {
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for z in &geometry.zones {
            lo = lo.min(z.aabb.mins - MARGIN);
            hi = hi.max(z.aabb.maxs + MARGIN);
        }
        hi.y += HEADROOM;
        let extent = hi - lo;
        let s = spacing.max((extent / MAX_DIMS.as_vec3()).max_element());
        let dims = (extent / s).ceil().as_uvec3().clamp(UVec3::ONE, MAX_DIMS);
        Self {
            min: lo,
            spacing: extent / dims.as_vec3(),
            dims,
        }
    }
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
    pool: Option<Arc<rayon::ThreadPool>>,
    entity: Option<Entity>,
    /// The volume's texture, kept while hidden so the bake survives GI off and report mode.
    image: Option<Handle<Image>>,
    hidden: bool,
    layout: Option<Layout>,
    /// The current volume's serial (see [`Volume::serial`]).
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
    mut volumes: Query<&mut IrradianceVolume>,
    mut baker: ResMut<Baker>,
) {
    let baker = &mut *baker;
    let intensity = SCALE * settings.strength;
    // off, or suppressed (report mode): hide the volume and pause, keeping the bake; a lighting change meanwhile
    // is caught on return
    let active = settings.enabled && !suppressed.0;
    baker.show(&mut commands, active, intensity);
    if !active {
        return;
    }
    if let Some(mut volume) = baker.entity.and_then(|e| volumes.get_mut(e).ok())
        && volume.intensity != intensity
    {
        volume.intensity = intensity;
    }

    let now = time.elapsed_secs_f64();
    baker.watch(now, Inputs::new(&sun, &settings), geometry.version);
    baker.collect(&settings);
    if baker.job.is_some() || geometry.zones.is_empty() {
        return;
    }
    if baker.due.is_some_and(|t| now >= t) {
        baker.restart(
            &geometry,
            &settings,
            intensity,
            &mut commands,
            &mut images,
            &shared.0,
        );
    }
    let Some(layout) = baker.layout else {
        return;
    };
    let Some(task) = baker.next_task(layout, camera.translation()) else {
        return;
    };
    let albedo = baker.albedo(&geometry, &materials, &images);
    let scene = Scene::new(
        geometry.zones.clone(),
        albedo,
        *sun,
        &settings,
        layout.spacing,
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

    /// Shows or hides the volume; hiding also cancels the running job.
    fn show(&mut self, commands: &mut Commands, show: bool, intensity: f32) {
        if !show {
            self.cancel();
            if let Some(entity) = self.entity
                && !self.hidden
            {
                commands.entity(entity).remove::<IrradianceVolume>();
                self.hidden = true;
            }
        } else if self.hidden {
            self.hidden = false;
            if let (Some(entity), Some(image)) = (self.entity, &self.image) {
                commands.entity(entity).insert(IrradianceVolume {
                    voxels: image.clone(),
                    intensity,
                    affects_lightmapped_meshes: true,
                });
            }
        }
    }

    /// Schedules a rebake once the inputs settle after a change, or geometry arrives.
    fn watch(&mut self, now: f64, inputs: Inputs, geometry_version: u32) {
        if self.inputs != Some(inputs) {
            if self.inputs.is_some() {
                self.due = Some(now + SUN_DELAY);
                self.cancel();
            }
            self.inputs = Some(inputs);
        }
        if self.geometry_version != geometry_version {
            self.geometry_version = geometry_version;
            self.due = Some(now + GEOMETRY_DELAY);
        }
    }

    /// Takes the finished job's result: marks its bricks baked, moving on to the next pass when all are.
    fn collect(&mut self, settings: &GiSettings) {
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
            Task::Bricks(bricks, _) if job.generation == self.generation => {
                for b in bricks {
                    let i = (b.x + self.bricks.x * (b.y + self.bricks.y * b.z)) as usize;
                    self.baked[i] = job.generation;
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
                    }
                }
            }
            Task::Bricks(..) => {}
        }
    }

    /// Starts a full bake: every brick goes stale, and the volume is replaced if the geometry or spacing moved it.
    fn restart(
        &mut self,
        geometry: &Geometry,
        settings: &GiSettings,
        intensity: f32,
        commands: &mut Commands,
        images: &mut Assets<Image>,
        shared: &SharedInner,
    ) {
        self.due = None;
        self.generation += 1;
        self.pass = 1;
        self.albedo = None;
        self.started = Some(Instant::now());
        let layout = Layout::fit(geometry, settings.spacing);
        if self.layout != Some(layout) {
            self.replace_volume(layout, intensity, commands, images, shared);
        }
    }

    fn replace_volume(
        &mut self,
        layout: Layout,
        intensity: f32,
        commands: &mut Commands,
        images: &mut Assets<Image>,
        shared: &SharedInner,
    ) {
        let Layout { min, spacing, dims } = layout;
        self.layout = Some(layout);
        self.serial += 1;
        let volume = Volume::new(min, spacing, dims, self.serial);
        let mut image = Image::new_uninit(
            volume.size(),
            TextureDimension::D3,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        let image = images.add(image);
        self.image = Some(image.clone());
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
            spacing.x,
            volume.data.len() >> 20
        );
        *shared.volume.write().unwrap() = Some(volume);
        *shared.uploads.lock().unwrap() = Uploads {
            image: Some(image.id()),
            serial: self.serial,
            boxes: Vec::new(),
        };
        match self.entity {
            Some(e) => {
                commands.entity(e).insert(bundle);
            }
            None => self.entity = Some(commands.spawn(bundle).id()),
        }
        self.quick_done = false;
        self.bricks = (dims + BRICK - 1) / BRICK;
        self.baked = vec![0; (self.bricks.x * self.bricks.y * self.bricks.z) as usize];
    }

    /// The quick pass, then the stale bricks nearest the camera; `None` when all are baked.
    fn next_task(&self, layout: Layout, camera: Vec3) -> Option<Task> {
        if !self.quick_done {
            return Some(Task::Quick);
        }
        let size = layout.spacing * BRICK as f32;
        let b = self.bricks;
        let mut stale: Vec<(f32, UVec3)> = (0..self.baked.len())
            .filter(|&i| self.baked[i] != self.generation)
            .map(|i| {
                let i = i as u32;
                let c = UVec3::new(i % b.x, (i / b.x) % b.y, i / (b.x * b.y));
                (
                    camera.distance_squared(layout.min + (c.as_vec3() + 0.5) * size),
                    c,
                )
            })
            .collect();
        if stale.is_empty() {
            return None;
        }
        stale.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let take = (JOB_PROBES / BRICK.pow(3)).max(1) as usize;
        Some(Task::Bricks(
            stale.into_iter().take(take).map(|(_, c)| c).collect(),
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
