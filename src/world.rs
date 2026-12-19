//! Loads `assets/world.json` (in `paths::assets`) and spawns every world segment's full-detail and
//! LOD scenes. Each mesh gets a [`VisibilityRange`]: full detail within the
//! zone's radius plus the [`DetailDistance`] of its centre, then a dithered
//! crossfade to its LOD shell. As each scene loads, its meshes get their final materials:
//! layered ([`crate::layers`]), still water ([`crate::water`]), glow, foliage, or the plain glTF one.
//! Also the unlit view ([`Unlit`]) and texture filtering ([`Anisotropy`]).

use std::collections::{HashMap, HashSet};

use bevy::{
    camera::visibility::{RenderLayers, VisibilityRange},
    ecs::system::SystemParam,
    gltf::{DefaultGltfImageSampler, GltfMaterialExtras, GltfMaterialName},
    image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    light::NotShadowCaster,
    math::Affine2,
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use serde::Deserialize;

use crate::layers::{
    self, BlendCache, BlendLayered, BlendStandard, LayeredCache, LayeredMaterial, TextureLoader,
};
use crate::water::{self, WaterMaterial, WaterQuality};

pub fn plugin(app: &mut App) {
    app.insert_resource(load_manifest())
        .init_resource::<Unlit>()
        .init_resource::<DetailDistance>()
        .init_resource::<Anisotropy>()
        .add_systems(Startup, spawn_zones.after(crate::menu::load_settings))
        .add_systems(
            Update,
            (
                apply_unlit.run_if(resource_changed::<Unlit>),
                apply_detail.run_if(resource_changed::<DetailDistance>),
                apply_anisotropy.run_if(resource_changed::<Anisotropy>),
                animate_water,
            ),
        );
}

#[derive(Deserialize, Resource)]
pub struct WorldManifest {
    pub start_zone: String,
    pub zones: HashMap<String, ZoneEntry>,
}

#[derive(Deserialize)]
pub struct ZoneEntry {
    pub spawn: [f32; 3],
    pub glb: String,
    pub lod_glb: Option<String>,
    /// Horizontal half-diagonal of the full-detail bounds. The converter
    /// places every mesh's origin at the zone centre, so `VisibilityRange`
    /// measures from there.
    pub radius: f32,
    /// The world segment this zone is part of: it switches detail with that
    /// segment, and its LOD shell stands in for this zone too.
    pub lod_parent: Option<String>,
}

fn load_manifest() -> WorldManifest {
    let path = crate::paths::assets().join("world.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "reading {}: {e}. Set up the map in the launcher",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "parsing {}: {e}. Set up the map again in the launcher",
            path.display()
        )
    })
}

/// Where the camera starts: the start zone's restart point.
pub fn spawn_point(manifest: &WorldManifest) -> Vec3 {
    manifest
        .zones
        .get(&manifest.start_zone)
        .map_or(Vec3::ZERO, |z| Vec3::from(z.spawn))
}

/// Shows the map unlit, to check textures without lighting: `THPG_UNLIT=1`.
#[derive(Resource)]
pub struct Unlit(pub bool);

impl Default for Unlit {
    fn default() -> Self {
        Self(std::env::var("THPG_UNLIT").is_ok_and(|v| v == "1"))
    }
}

/// Full detail is kept within a zone's radius plus this distance from its centre, in metres; LOD shells beyond.
/// Lower is faster: fewer meshes to draw, for the camera and every shadow cascade. The pause menu edits it;
/// `THPG_DETAIL` sets the start value.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct DetailDistance(pub f32);

impl Default for DetailDistance {
    fn default() -> Self {
        Self(
            std::env::var("THPG_DETAIL")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(100.0),
        )
    }
}

/// Anisotropic filtering of the map's textures, as the sampler's clamp (1: off). The pause menu edits it.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct Anisotropy(pub u16);

impl Default for Anisotropy {
    fn default() -> Self {
        Self(16)
    }
}

/// Trilinear filtering with this much anisotropy (wgpu wants all filters linear for it), repeating.
pub fn sampler(anisotropy: Anisotropy) -> ImageSamplerDescriptor {
    ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: anisotropy.0.max(1),
        ..default()
    }
}

/// Width of the crossfade between full detail and the LOD shell.
const FADE: f32 = 40.0;
/// Beyond the camera's far plane.
const FAR: f32 = 1.0e6;

/// Every mesh of a zone's full-detail scene or LOD shell.
#[derive(Component, Clone, Copy)]
pub struct ZoneMesh {
    pub lod: bool,
    /// Whether the zone has a LOD shell to switch to (its own or its segment's).
    has_lod: bool,
    /// Horizontal half-diagonal of the zone's full-detail bounds.
    radius: f32,
}

impl ZoneMesh {
    fn range(self, detail: DetailDistance) -> VisibilityRange {
        // distance from the zone centre at which full detail hands over to the LOD shell
        let switch = self.radius + detail.0;
        if !self.has_lod {
            VisibilityRange::abrupt(0.0, FAR)
        } else if self.lod {
            VisibilityRange {
                start_margin: switch..switch + FADE,
                end_margin: FAR..FAR,
                use_aabb: false,
            }
        } else {
            VisibilityRange {
                start_margin: 0.0..0.0,
                end_margin: switch..switch + FADE,
                use_aabb: false,
            }
        }
    }
}

/// On a zone's scene roots: the zone's world.json key.
#[derive(Component)]
pub struct ZoneName(pub String);

/// On a zone's scene roots: the folder of its glTF files, which texture paths are relative to.
#[derive(Component)]
struct ZoneDir(String);

/// Render layer of [ShadowProxy] meshes: the sun sees it, cameras don't.
pub const SHADOW_LAYER: usize = 1;

/// Casts the shadow of a blended mesh (its parent) without being drawn.
#[derive(Component)]
pub struct ShadowProxy;

/// Water drawn with the plain material (sloped water: fountains, falls; the converter names its materials
/// `water_*`): glossy, and its normal map scrolls slowly so the reflections move.
#[derive(Component)]
struct ScrollingWater;

/// Light panels (the converter names their materials `glow_*`): the game draws
/// them additive, unlit.
#[derive(Component)]
struct Glow;

/// Foliage (the converter marks it, extras `foliage`): its normals are its plant's (see `convert::foliage`), so it
/// draws without specular, both faces with the same normal, and lets this much light through from behind.
const FOLIAGE_TRANSMISSION: f32 = 0.35;

/// Normal map tiling and drift of water surfaces, in UV units (per second). The
/// converter already scales water UVs to a fixed world size.
const WATER_TILING: f32 = 1.0;
const WATER_DRIFT: Vec2 = Vec2::new(0.012, 0.007);

fn spawn_zones(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    manifest: Res<WorldManifest>,
    anisotropy: Res<Anisotropy>,
    gltf_sampler: Res<DefaultGltfImageSampler>,
) {
    // the glTF loader builds each texture's sampler on this one (address modes from the glTF)
    gltf_sampler.set(&sampler(*anisotropy));
    for (name, zone) in &manifest.zones {
        let has_lod = zone.lod_glb.is_some() || zone.lod_parent.is_some();
        let scenes =
            std::iter::once((&zone.glb, false)).chain(zone.lod_glb.iter().map(|p| (p, true)));
        for (path, lod) in scenes {
            commands
                .spawn((
                    WorldAssetRoot(
                        asset_server.load(GltfAssetLabel::Scene(0).from_asset(path.clone())),
                    ),
                    ZoneMesh {
                        lod,
                        has_lod,
                        radius: zone.radius,
                    },
                    ZoneName(name.clone()),
                    ZoneDir(path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string()),
                    Transform::default(),
                ))
                .observe(prepare_zone_meshes);
        }
    }
}

/// Every material asset type the map's meshes use.
#[derive(SystemParam)]
struct MapMaterials<'w> {
    standard: ResMut<'w, Assets<StandardMaterial>>,
    layered: ResMut<'w, Assets<LayeredMaterial>>,
    blend_standard: ResMut<'w, Assets<BlendStandard>>,
    blend_layered: ResMut<'w, Assets<BlendLayered>>,
    water: ResMut<'w, Assets<WaterMaterial>>,
}

/// A mesh of a loaded zone scene, with its glTF material.
struct ZoneNode<'a> {
    entity: Entity,
    mesh: &'a Mesh3d,
    material: &'a Handle<StandardMaterial>,
    /// The glTF material's name ("" without one).
    name: &'a str,
    /// The glTF material's extras (JSON).
    extras: Option<&'a str>,
    zone: ZoneMesh,
}

/// A glTF mesh and its material.
type GltfMesh = (
    &'static Mesh3d,
    &'static MeshMaterial3d<StandardMaterial>,
    Option<&'static GltfMaterialName>,
    Option<&'static GltfMaterialExtras>,
);

/// Runs once per loaded scene. Gives every mesh its LOD range and its final material (see [`MeshSetup::prepare`]).
fn prepare_zone_meshes(
    ready: On<WorldInstanceReady>,
    zones: Query<(&ZoneMesh, &ZoneDir)>,
    children: Query<&Children>,
    nodes: Query<GltfMesh>,
    mut setup: MeshSetup,
) {
    let Ok((&zone, dir)) = zones.get(ready.entity) else {
        return;
    };
    for entity in children.iter_descendants(ready.entity) {
        let Ok((mesh, MeshMaterial3d(material), name, extras)) = nodes.get(entity) else {
            continue;
        };
        let node = ZoneNode {
            entity,
            mesh,
            material,
            name: name.map_or("", |n| n.0.as_str()),
            extras: extras.map(|e| e.value.as_str()),
            zone,
        };
        setup.prepare(&node, &dir.0);
    }
}

#[derive(SystemParam)]
struct MeshSetup<'w, 's> {
    commands: Commands<'w, 's>,
    detail: Res<'w, DetailDistance>,
    unlit: Res<'w, Unlit>,
    anisotropy: Res<'w, Anisotropy>,
    water_quality: Res<'w, WaterQuality>,
    asset_server: Res<'w, AssetServer>,
    meshes: Res<'w, Assets<Mesh>>,
    materials: MapMaterials<'w>,
    layered_cache: ResMut<'w, LayeredCache>,
    blend_cache: ResMut<'w, BlendCache>,
}

impl MeshSetup<'_, '_> {
    /// Gives the mesh its LOD range, and the game's layered material where the converter wrote a recipe, the water
    /// material if it's level water, else the plain one tuned for its kind. Blended materials draw through a
    /// non-bindless copy, with a shadow proxy. The converter also stores the game's baked lighting as the glTF
    /// occlusion texture for generic viewers; it isn't ambient occlusion, so it's dropped here.
    fn prepare(&mut self, node: &ZoneNode, dir: &str) {
        self.commands
            .entity(node.entity)
            .insert((node.zone, node.zone.range(*self.detail)));
        // before the layered material copies it
        if layers::flag(node.extras, "foliage") {
            self.foliage(node.material);
        }
        if let Some(extras) = node.extras
            && self.layered(node, extras, dir)
        {
            return;
        }
        let water = node.name.starts_with("water_");
        if water && self.still_water(node) {
            return;
        }
        self.plain(node, water);
    }

    fn foliage(&mut self, material: &Handle<StandardMaterial>) {
        if let Some(mut mat) = self.materials.standard.get_mut(material) {
            mat.reflectance = 0.0;
            mat.perceptual_roughness = 1.0;
            mat.diffuse_transmission = FOLIAGE_TRANSMISSION;
            mat.double_sided = false;
            mat.cull_mode = None;
        }
    }

    /// Swaps in the layered material if the extras hold a recipe.
    fn layered(&mut self, node: &ZoneNode, extras: &str, dir: &str) -> bool {
        let loader = TextureLoader {
            asset_server: &self.asset_server,
            dir,
            anisotropy: *self.anisotropy,
        };
        let Some(handle) = self.layered_cache.material(
            &loader,
            node.name,
            extras,
            self.materials.standard.get(node.material),
            &mut self.materials.layered,
        ) else {
            return false;
        };
        let mut blend = None;
        if let Some(mut material) = self.materials.layered.get_mut(&handle) {
            material.base.unlit = self.unlit.0;
            if matches!(material.base.alpha_mode, AlphaMode::Blend) {
                blend = Some(self.blend_cache.layered(
                    &handle,
                    &material,
                    layers::depth_write(Some(extras)),
                    &mut self.materials.blend_layered,
                ));
            }
        }
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>();
        match blend {
            Some(blend) => {
                self.commands
                    .entity(node.entity)
                    .insert(MeshMaterial3d(blend));
                self.shadow_proxy(node, MeshMaterial3d(handle));
            }
            None => {
                self.commands
                    .entity(node.entity)
                    .insert(MeshMaterial3d(handle));
            }
        }
        true
    }

    /// Swaps in the water material if the mesh is level.
    fn still_water(&mut self, node: &ZoneNode) -> bool {
        let Some(mesh) = self.meshes.get(&node.mesh.0).filter(|m| water::is_level(m)) else {
            return false;
        };
        let material = self
            .materials
            .water
            .add(water::material(mesh, *self.water_quality));
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(material), NotShadowCaster));
        true
    }

    /// Tunes the glTF material: sloped water, glow panels, blended surfaces.
    fn plain(&mut self, node: &ZoneNode, water: bool) {
        let glow = node.name.starts_with("glow_");
        let mut entity = self.commands.entity(node.entity);
        if water {
            entity.insert(ScrollingWater);
        }
        if glow {
            entity.insert((Glow, NotShadowCaster));
        }
        let Some(mut mat) = self.materials.standard.get_mut(node.material) else {
            return;
        };
        mat.occlusion_texture = None;
        mat.unlit = self.unlit.0 || glow;
        if water {
            mat.reflectance = 0.5;
            mat.uv_transform = Affine2::from_scale(Vec2::splat(WATER_TILING));
        }
        if glow {
            mat.alpha_mode = AlphaMode::Add;
        }
        if !matches!(mat.alpha_mode, AlphaMode::Blend) {
            return;
        }
        let blend = self.blend_cache.standard(
            node.material,
            &mat,
            layers::depth_write(node.extras),
            &mut self.materials.blend_standard,
        );
        drop(mat);
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert(MeshMaterial3d(blend));
        self.shadow_proxy(node, MeshMaterial3d(node.material.clone()));
    }

    /// Blend materials can't be bindless (see [BlendCache]), so each is its own bind group, and every shadow cascade
    /// would switch between them: at four cascades that cost a third of the frame rate. Instead the blended mesh
    /// casts no shadow, and a copy with the original bindless material that only the sun sees ([SHADOW_LAYER])
    /// casts it. It inherits the mesh's visibility and gets its LOD range.
    fn shadow_proxy(&mut self, node: &ZoneNode, material: impl Bundle) {
        self.commands.entity(node.entity).insert(NotShadowCaster);
        self.commands.spawn((
            ShadowProxy,
            node.mesh.clone(),
            material,
            RenderLayers::layer(SHADOW_LAYER),
            node.zone,
            node.zone.range(*self.detail),
            ChildOf(node.entity),
        ));
    }
}

/// A plain material, blended or not.
type PlainMaterial = AnyOf<(
    &'static MeshMaterial3d<StandardMaterial>,
    &'static MeshMaterial3d<BlendStandard>,
)>;

fn animate_water(
    time: Res<Time>,
    water: Query<PlainMaterial, With<ScrollingWater>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut blended: ResMut<Assets<BlendStandard>>,
) {
    let transform = Affine2::from_scale_angle_translation(
        Vec2::splat(WATER_TILING),
        0.0,
        (WATER_DRIFT * time.elapsed_secs()).fract(),
    );
    let mut seen = HashSet::new();
    for (standard, blend) in &water {
        if let Some(MeshMaterial3d(material)) = standard
            && seen.insert(material.id().untyped())
            && let Some(mut mat) = materials.get_mut(material)
        {
            mat.uv_transform = transform;
        }
        if let Some(MeshMaterial3d(material)) = blend
            && seen.insert(material.id().untyped())
            && let Some(mut mat) = blended.get_mut(material)
        {
            mat.base.uv_transform = transform;
        }
    }
}

fn apply_unlit(
    unlit: Res<Unlit>,
    standard_meshes: Query<&MeshMaterial3d<StandardMaterial>, (With<ZoneMesh>, Without<Glow>)>,
    layered_meshes: Query<&MeshMaterial3d<LayeredMaterial>, With<ZoneMesh>>,
    mut materials: MapMaterials,
) {
    for MeshMaterial3d(material) in &standard_meshes {
        if let Some(mut mat) = materials.standard.get_mut(material) {
            mat.unlit = unlit.0;
        }
    }
    for MeshMaterial3d(material) in &layered_meshes {
        if let Some(mut mat) = materials.layered.get_mut(material) {
            mat.base.unlit = unlit.0;
        }
    }
    for (_, mat) in materials.blend_standard.iter_mut() {
        mat.base.unlit = unlit.0;
    }
    for (_, mat) in materials.blend_layered.iter_mut() {
        mat.base.base.unlit = unlit.0;
    }
}

/// Applies a changed [`Anisotropy`] to textures already loaded (those with mipmaps: the map's) and to those still
/// to load.
fn apply_anisotropy(
    anisotropy: Res<Anisotropy>,
    gltf_sampler: Res<DefaultGltfImageSampler>,
    mut images: ResMut<Assets<Image>>,
    mut materials: MapMaterials,
) {
    gltf_sampler.set(&sampler(*anisotropy));
    let clamp = anisotropy.0.max(1);
    let ids: Vec<_> = images
        .iter()
        .filter(|(_, image)| {
            image.texture_descriptor.mip_level_count > 1
                && matches!(&image.sampler, ImageSampler::Descriptor(d) if d.anisotropy_clamp != clamp)
        })
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return;
    }
    for id in ids {
        if let Some(mut image) = images.get_mut(id)
            && let ImageSampler::Descriptor(d) = &mut image.sampler
        {
            d.anisotropy_clamp = clamp;
        }
    }
    // iterating mutably marks every material modified, so its bind group picks up the new samplers
    for _ in materials.standard.iter_mut() {}
    for _ in materials.layered.iter_mut() {}
    for _ in materials.blend_standard.iter_mut() {}
    for _ in materials.blend_layered.iter_mut() {}
    for _ in materials.water.iter_mut() {}
}

/// Applies a changed [`DetailDistance`] to every zone mesh's range.
fn apply_detail(detail: Res<DetailDistance>, mut meshes: Query<(&ZoneMesh, &mut VisibilityRange)>) {
    for (zone, mut range) in &mut meshes {
        *range = zone.range(*detail);
    }
}
