//! Loads `assets/world.json` (in `paths::assets`) and spawns every world segment's full-detail and LOD scenes; which of
//! them show is [`crate::world::zones`]' choice. As each scene loads, its meshes get their final materials: layered
//! ([`crate::render::layers`]), still or flowing water ([`crate::render::water`]), puddles
//! ([`crate::render::puddles`]), foliage, or the plain glTF one. Embedded occluders block sunlight and GI.
//! [`SceneMeshes`] lists a scene's placed meshes for the geometry built from them: collision and the GI bake. Also the unlit view ([`Unlit`]), texture
//! filtering ([`Anisotropy`]), the areas' ambient loops (`ambience`), water sounds (`water_sounds`), what stands still
//! in the breeze (`wind`), which meshes cast shadows (`casters`) and objects that spin ([`SPINNING`]).

pub mod ambience;
pub mod casters;
pub mod lights;
pub mod portals;
pub mod spawns;
pub mod tags;
pub mod water_sounds;
pub mod wind;
pub mod zones;

use std::collections::HashMap;

use bevy::{
    camera::visibility::RenderLayers,
    ecs::system::{EntityCommands, SystemParam},
    gltf::{DefaultGltfImageSampler, GltfMaterialExtras, GltfMaterialName},
    image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    light::{NotShadowCaster, TransmittedShadowReceiver},
    math::Affine3A,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use serde::Deserialize;

use crate::paths::Data;
use crate::render::layers::{
    self, BlendCache, BlendLayered, BlendStandard, LayeredCache, LayeredMaterial, Layers,
    TextureLoader,
};
use crate::render::puddles::{Puddle, Puddles};
use crate::render::water::{self, FlowMaterial, WaterMaterial, WaterQuality};

pub fn plugin(app: &mut App) {
    app.insert_resource(load_manifest())
        .insert_resource(lights::Lights::load())
        .insert_resource(spawns::Spawns::load())
        .add_plugins((
            portals::plugin,
            tags::plugin,
            zones::plugin,
            ambience::plugin,
            water_sounds::plugin,
            wind::plugin,
            casters::plugin,
        ))
        .init_resource::<Unlit>()
        .init_resource::<Anisotropy>()
        .add_systems(Startup, spawn_zones.after(crate::ui::menu::load_settings))
        .add_systems(
            Update,
            (
                apply_unlit.run_if(resource_changed::<Unlit>),
                apply_anisotropy.run_if(resource_changed::<Anisotropy>),
                spin,
            ),
        );
}

#[derive(Deserialize, Resource)]
pub struct WorldManifest {
    pub zones: HashMap<String, ZoneEntry>,
}

#[derive(Deserialize)]
pub struct ZoneEntry {
    pub glb: String,
    pub lod_glb: Option<String>,
    /// The world segment this zone is part of: it draws as that segment does,
    /// and its LOD shell stands in for this zone too.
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

/// Shows the map unlit, to check textures without lighting: `THPG_UNLIT=1`.
#[derive(Resource)]
pub struct Unlit(pub bool);

impl Default for Unlit {
    fn default() -> Self {
        Self(crate::env::flag("THPG_UNLIT"))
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

/// Every mesh of a zone's full-detail scene or LOD shell, and the scene roots.
#[derive(Component, Clone, Copy)]
pub struct ZoneMesh {
    pub lod: bool,
}

/// On a zone's scene roots: the zone's world.json key.
#[derive(Component)]
pub struct ZoneName(pub String);

/// On a zone's scene roots: the folder of its glTF files, which texture paths are relative to.
#[derive(Component)]
struct ZoneDir(String);

/// Render layer of shadow proxies and occluders: the sun sees it, cameras don't.
pub const SHADOW_LAYER: usize = 1;

/// A duplicate of a visible mesh, skipped by GI and collision.
#[derive(Component)]
pub struct ShadowProxy;

/// A real surface for lighting, excluded from drone collision.
#[derive(Component)]
pub struct Occluder;

/// Read the single primitive now so it is available when the zone's geometry is gathered.
fn occluder(zone: &str) -> Option<(Mesh, Transform)> {
    let bytes: &[u8] = match zone {
        "Z_LANSDOWNE" => include_bytes!("../../data/occluders/Z_LANSDOWNE.glb"),
        "Z_MUSEUMS" => include_bytes!("../../data/occluders/Z_MUSEUMS.glb"),
        "Z_PB_BRIDGE" => include_bytes!("../../data/occluders/Z_PB_BRIDGE.glb"),
        "Z_SECRET" => include_bytes!("../../data/occluders/Z_SECRET.glb"),
        "Z_WP_BRIDGE" => include_bytes!("../../data/occluders/Z_WP_BRIDGE.glb"),
        _ => return None,
    };
    let glb = bevy::gltf::gltf::Gltf::from_slice(bytes).expect("occluder GLB");
    let node = glb.nodes().next().expect("occluder node");
    let source = node.mesh().expect("occluder mesh");
    let primitive = source.primitives().next().expect("occluder primitive");
    let reader = primitive.reader(|_| glb.blob.as_deref());
    let positions = reader
        .read_positions()
        .expect("positions")
        .collect::<Vec<_>>();
    let normals = reader.read_normals().expect("normals").collect::<Vec<_>>();
    let indices = reader.read_indices().expect("indices").into_u32().collect();
    let mesh = Mesh::new(PrimitiveTopology::TriangleList, default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices));
    let transform = Transform::from_matrix(Mat4::from_cols_array_2d(&node.transform().matrix()));
    Some((mesh, transform))
}

/// Foliage (the converter marks it, extras `foliage`): its normals are its plant's (see `convert::foliage`), so it
/// draws without specular and both faces with the same normal; this much light passes through from behind.
const FOLIAGE_TRANSMISSION: f32 = 0.35;

/// Depth bias of every LOD shell material, so where a shell and full detail overlap (both drawn), full detail wins.
/// Depth is reverse-Z float, so a constant bias moves a surface by a share of its distance: about 0.5% here. Not
/// applied in shadow passes (`bevy_pbr` patch).
const LOD_DEPTH_BIAS: f32 = -40_000.0;

/// Objects that turn about the vertical in the game, as (zone, node name, rad/s; positive is counter-clockwise
/// from above). Only the visible primitives rotate. Shadows, collision and GI stay as converted.
const SPINNING: &[(&str, &str, f32)] = &[
    // Harbor fountain globe: one turn a minute
    ("Z_HARBOR", "d2b0d66b", std::f32::consts::TAU / 60.0),
];

/// Turns its entity about the vertical, rad/s.
#[derive(Component)]
struct Spin(f32);

fn spin(time: Res<Time>, mut spinning: Query<(&Spin, &mut Transform)>) {
    for (spin, mut transform) in &mut spinning {
        transform.rotate_y(spin.0 * time.delta_secs());
    }
}

fn spawn_zones(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    manifest: Res<WorldManifest>,
    anisotropy: Res<Anisotropy>,
    gltf_sampler: Res<DefaultGltfImageSampler>,
) {
    // the glTF loader builds each texture's sampler on this one (address modes from the glTF)
    gltf_sampler.set(&sampler(*anisotropy));
    let shadow_material = materials.add(StandardMaterial {
        base_color: Color::BLACK,
        unlit: true,
        double_sided: true,
        cull_mode: None,
        ..default()
    });
    for (name, zone) in &manifest.zones {
        let scenes =
            std::iter::once((&zone.glb, false)).chain(zone.lod_glb.iter().map(|p| (p, true)));
        for (path, lod) in scenes {
            let mut root = commands.spawn((
                WorldAssetRoot(
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(path.clone())),
                ),
                ZoneMesh { lod },
                ZoneName(name.clone()),
                ZoneDir(path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string()),
                Transform::default(),
            ));
            root.observe(prepare_zone_meshes);
            if !lod && let Some((mesh, transform)) = occluder(name) {
                root.with_child((
                    Occluder,
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(shadow_material.clone()),
                    MapSurface::Standard(shadow_material.clone()),
                    transform,
                    RenderLayers::layer(SHADOW_LAYER),
                ));
            }
        }
    }
}

/// A map mesh's material, which stays available while inspection draws the mesh in a debug colour. Water has none:
/// its shaders are its own.
#[derive(Component, Clone, PartialEq, Eq, Hash)]
pub enum MapSurface {
    Standard(Handle<StandardMaterial>),
    Layered(Handle<LayeredMaterial>),
    BlendStandard(Handle<BlendStandard>),
    BlendLayered(Handle<BlendLayered>),
}

impl MapSurface {
    /// Draws the mesh with it, in place of its [`StandardMaterial`].
    pub fn show(&self, mesh: &mut EntityCommands) {
        fn swap<M: Material>(mesh: &mut EntityCommands, material: &Handle<M>) {
            mesh.remove::<MeshMaterial3d<StandardMaterial>>()
                .insert(MeshMaterial3d(material.clone()));
        }
        match self {
            Self::Standard(h) => {
                mesh.insert(MeshMaterial3d(h.clone()));
            }
            Self::Layered(h) => swap(mesh, h),
            Self::BlendStandard(h) => swap(mesh, h),
            Self::BlendLayered(h) => swap(mesh, h),
        }
    }

    /// Draws the mesh with `colour` instead of it.
    pub fn cover(&self, mesh: &mut EntityCommands, colour: Handle<StandardMaterial>) {
        match self {
            Self::Standard(_) => mesh,
            Self::Layered(_) => mesh.remove::<MeshMaterial3d<LayeredMaterial>>(),
            Self::BlendStandard(_) => mesh.remove::<MeshMaterial3d<BlendStandard>>(),
            Self::BlendLayered(_) => mesh.remove::<MeshMaterial3d<BlendLayered>>(),
        }
        .insert(MeshMaterial3d(colour));
    }
}

/// Every material asset type the map's meshes use.
#[derive(SystemParam)]
pub struct MapMaterials<'w> {
    standard: ResMut<'w, Assets<StandardMaterial>>,
    layered: ResMut<'w, Assets<LayeredMaterial>>,
    blend_standard: ResMut<'w, Assets<BlendStandard>>,
    blend_layered: ResMut<'w, Assets<BlendLayered>>,
    water: ResMut<'w, Assets<WaterMaterial>>,
    flowing: ResMut<'w, Assets<FlowMaterial>>,
}

impl MapMaterials<'_> {
    /// A surface's PBR base, and its layers if it has any.
    pub fn get(&self, surface: &MapSurface) -> Option<(&StandardMaterial, Option<&Layers>)> {
        Some(match surface {
            MapSurface::Standard(h) => (self.standard.get(h)?, None),
            MapSurface::BlendStandard(h) => (&self.blend_standard.get(h)?.base, None),
            MapSurface::Layered(h) => {
                let material = self.layered.get(h)?;
                (&material.base, Some(&material.extension))
            }
            MapSurface::BlendLayered(h) => {
                let material = &self.blend_layered.get(h)?.base;
                (&material.base, Some(&material.extension))
            }
        })
    }

    /// Changes a surface's PBR base.
    pub fn edit(&mut self, surface: &MapSurface, change: impl FnOnce(&mut StandardMaterial)) {
        match surface {
            MapSurface::Standard(h) => {
                if let Some(mut material) = self.standard.get_mut(h) {
                    change(&mut material);
                }
            }
            MapSurface::BlendStandard(h) => {
                if let Some(mut material) = self.blend_standard.get_mut(h) {
                    change(&mut material.base);
                }
            }
            MapSurface::Layered(h) => {
                if let Some(mut material) = self.layered.get_mut(h) {
                    change(&mut material.base);
                }
            }
            MapSurface::BlendLayered(h) => {
                if let Some(mut material) = self.blend_layered.get_mut(h) {
                    change(&mut material.base.base);
                }
            }
        }
    }
}

/// A loaded zone scene's meshes as placed in the world, without the [`ShadowProxy`] copies.
#[derive(SystemParam)]
pub struct SceneMeshes<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    nodes: Query<'w, 's, (&'static Transform, Option<&'static ChildOf>)>,
    meshes: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            Option<&'static GltfMaterialName>,
            Has<Occluder>,
        ),
        Without<ShadowProxy>,
    >,
}

pub struct PlacedMesh<'a> {
    pub entity: Entity,
    pub mesh: &'a Handle<Mesh>,
    /// The glTF material's name ("" without one).
    pub material: &'a str,
    /// An [`Occluder`].
    pub occluder: bool,
    pub transform: Affine3A,
}

impl SceneMeshes<'_, '_> {
    /// The meshes under the scene root `root`.
    pub fn of(&self, root: Entity) -> impl Iterator<Item = PlacedMesh<'_>> {
        self.children.iter_descendants(root).filter_map(|entity| {
            let (mesh, material, occluder) = self.meshes.get(entity).ok()?;
            Some(PlacedMesh {
                entity,
                mesh: &mesh.0,
                material: material.map_or("", |m| m.0.as_str()),
                occluder,
                transform: self.transform(entity),
            })
        })
    }

    /// From the nodes' own transforms: `GlobalTransform` isn't up to date when a scene has just loaded.
    fn transform(&self, entity: Entity) -> Affine3A {
        let mut transform = Affine3A::IDENTITY;
        let mut node = Some(entity);
        while let Some(entity) = node
            && let Ok((local, parent)) = self.nodes.get(entity)
        {
            transform = local.compute_affine() * transform;
            node = parent.map(ChildOf::parent);
        }
        transform
    }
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
    /// One of [`SPINNING`]'s meshes.
    spinning: bool,
}

/// A glTF mesh and its material.
type GltfMesh = (
    &'static Mesh3d,
    &'static Transform,
    &'static MeshMaterial3d<StandardMaterial>,
    Option<&'static GltfMaterialName>,
    Option<&'static GltfMaterialExtras>,
);

/// Runs once per loaded scene. Gives every mesh its final material (see [`MeshSetup::prepare`]).
fn prepare_zone_meshes(
    ready: On<WorldInstanceReady>,
    zones: Query<(&ZoneMesh, &ZoneDir, &ZoneName)>,
    children: Query<&Children>,
    nodes: Query<GltfMesh, Without<Occluder>>,
    names: Query<&Name>,
    mut setup: MeshSetup,
) {
    let Ok((&zone, dir, zone_name)) = zones.get(ready.entity) else {
        return;
    };
    let mut spinners = Vec::new();
    for entity in children.iter_descendants(ready.entity) {
        if let Ok(name) = names.get(entity)
            && let Some(&(_, _, speed)) = SPINNING
                .iter()
                .find(|(z, n, _)| *z == zone_name.0 && *n == name.as_str())
        {
            // The globe is opaque and spherical. The sun sees a stationary
            // sibling sharing its mesh, so spinning never invalidates a cascade.
            for child in children.get(entity).into_iter().flatten() {
                let Ok((mesh, transform, material, name, _)) = nodes.get(*child) else {
                    continue;
                };
                spinners.push(*child);
                setup
                    .commands
                    .entity(*child)
                    .insert((Spin(speed), NotShadowCaster));
                setup.commands.spawn((
                    ShadowProxy,
                    mesh.clone(),
                    *transform,
                    material.clone(),
                    RenderLayers::layer(SHADOW_LAYER),
                    casters::Caster(name.map_or(String::new(), |n| n.0.clone())),
                    zone,
                    ChildOf(entity),
                ));
            }
        }
        let Ok((mesh, _, MeshMaterial3d(material), name, extras)) = nodes.get(entity) else {
            continue;
        };
        let node = ZoneNode {
            entity,
            mesh,
            material,
            name: name.map_or("", |n| n.0.as_str()),
            extras: extras.map(|e| e.value.as_str()),
            zone,
            spinning: spinners.contains(&entity),
        };
        setup.prepare(&node, &dir.0);
    }
}

impl ZoneNode<'_> {
    fn depth_bias(&self) -> f32 {
        if self.zone.lod { LOD_DEPTH_BIAS } else { 0.0 }
    }
}

#[derive(SystemParam)]
struct MeshSetup<'w, 's> {
    commands: Commands<'w, 's>,
    unlit: Res<'w, Unlit>,
    anisotropy: Res<'w, Anisotropy>,
    water_quality: Res<'w, WaterQuality>,
    puddles: Res<'w, Puddles>,
    asset_server: Res<'w, AssetServer>,
    meshes: Res<'w, Assets<Mesh>>,
    materials: MapMaterials<'w>,
    layered_cache: ResMut<'w, LayeredCache>,
    blend_cache: ResMut<'w, BlendCache>,
    /// Flowing water materials built, by zone folder, glTF material name and LOD, and whether level parts run reversed.
    flow_cache: Local<'s, HashMap<(String, String, bool, bool), Handle<FlowMaterial>>>,
}

impl MeshSetup<'_, '_> {
    /// Gives the mesh the game's layered material where the converter wrote a recipe, the puddle material if it's listed
    /// as one, the still water one if it's other level water, the flowing one if sloped, else the plain one tuned for
    /// its kind. Blended materials draw through a non-bindless copy, with a shadow proxy. The converter also stores the
    /// game's baked lighting as the glTF occlusion texture for generic viewers; it isn't ambient occlusion, so it's
    /// dropped here.
    fn prepare(&mut self, node: &ZoneNode, dir: &str) {
        self.commands.entity(node.entity).insert(node.zone);
        // before the layered material copies it
        if layers::flag(node.extras, "foliage") {
            // or the sun shines through its leaves indoors
            self.commands
                .entity(node.entity)
                .insert(TransmittedShadowReceiver);
            self.foliage(node.material);
        }
        // foliage, flags, banners
        if self
            .meshes
            .get(&node.mesh.0)
            .is_some_and(|m| m.contains_attribute(bevy::pbr::SWAY))
        {
            self.commands
                .entity(node.entity)
                .insert(wind::Swaying(node.name.to_string()));
        }
        if let Some(extras) = node.extras
            && self.layered(node, extras, dir)
        {
            return;
        }
        if node.name.starts_with("water_") {
            if self.puddles.contains(dir, node.name) {
                self.puddle(node);
            } else if !self.still_water(node) {
                self.flowing_water(node, dir);
            }
            return;
        }
        self.plain(node);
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
        let Some(material) = self.layered_cache.material(
            &loader,
            node.name,
            extras,
            self.materials.standard.get(node.material),
            node.depth_bias(),
            &mut self.materials.layered,
        ) else {
            return false;
        };
        let mut blend = None;
        if let Some(mut layered) = self.materials.layered.get_mut(&material) {
            layered.base.unlit = self.unlit.0;
            if matches!(layered.base.alpha_mode, AlphaMode::Blend) {
                blend = Some(self.blend_cache.layered(
                    &material,
                    &layered,
                    layers::depth_write(Some(extras)),
                    &mut self.materials.blend_layered,
                ));
            }
        }
        match blend {
            Some(blend) => {
                self.surface(node, MapSurface::BlendLayered(blend));
                self.shadow_proxy(node, MeshMaterial3d(material));
            }
            None => self.surface(node, MapSurface::Layered(material)),
        }
        true
    }

    /// Gives the mesh its final material.
    fn surface(&mut self, node: &ZoneNode, surface: MapSurface) {
        let mut mesh = self.commands.entity(node.entity);
        surface.show(&mut mesh);
        // blended meshes cast through their proxy instead, spinning ones through their stationary copy
        let blended = matches!(
            surface,
            MapSurface::BlendStandard(_) | MapSurface::BlendLayered(_)
        );
        mesh.insert(surface);
        if !blended && !node.spinning {
            mesh.insert(casters::Caster(node.name.to_string()));
        }
    }

    /// Swaps in the water material if the mesh is level.
    fn still_water(&mut self, node: &ZoneNode) -> bool {
        let Some(mesh) = self.meshes.get(&node.mesh.0).filter(|m| water::is_level(m)) else {
            return false;
        };
        let mut material = water::material(mesh, *self.water_quality);
        material.base.depth_bias = node.depth_bias();
        let material = self.materials.water.add(material);
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(material), NotShadowCaster));
        true
    }

    /// Swaps in the flowing water material (sloped water: fountains, falls).
    fn flowing_water(&mut self, node: &ZoneNode, dir: &str) {
        let extras = water::flow_extras(node.extras).unwrap_or_default();
        let reversed = self
            .meshes
            .get(&node.mesh.0)
            .is_some_and(|m| water::level_reversed(m, &extras));
        let key = (
            dir.to_string(),
            node.name.to_string(),
            node.zone.lod,
            reversed,
        );
        let handle = match self.flow_cache.get(&key) {
            Some(handle) => handle.clone(),
            None => {
                let Some(gltf) = self.materials.standard.get(node.material) else {
                    return;
                };
                let loader = TextureLoader {
                    asset_server: &self.asset_server,
                    dir,
                    anisotropy: *self.anisotropy,
                };
                let flow_map = extras.flow_map.as_deref().map(|t| loader.load(t));
                let mut material =
                    water::flow_material(gltf, &extras, flow_map, reversed, *self.water_quality);
                material.base.depth_bias = node.depth_bias();
                material.base.unlit = self.unlit.0;
                let handle = self.materials.flowing.add(material);
                self.flow_cache.insert(key, handle.clone());
                handle
            }
        };
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(handle), NotShadowCaster));
    }

    /// Swaps in a puddle's material.
    fn puddle(&mut self, node: &ZoneNode) {
        let mut material = water::puddle_material(*self.water_quality);
        material.base.depth_bias = node.depth_bias();
        material.base.unlit = self.unlit.0;
        let material = self.materials.water.add(material);
        self.commands
            .entity(node.entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(material), NotShadowCaster, Puddle));
    }

    /// Tunes the glTF material: blended surfaces.
    fn plain(&mut self, node: &ZoneNode) {
        let Some(mut mat) = self.materials.standard.get_mut(node.material) else {
            return;
        };
        mat.occlusion_texture = None;
        mat.depth_bias = node.depth_bias();
        mat.unlit = self.unlit.0;
        if !matches!(mat.alpha_mode, AlphaMode::Blend) {
            drop(mat);
            self.surface(node, MapSurface::Standard(node.material.clone()));
            return;
        }
        let blend = self.blend_cache.standard(
            node.material,
            &mat,
            layers::depth_write(node.extras),
            &mut self.materials.blend_standard,
        );
        drop(mat);
        self.surface(node, MapSurface::BlendStandard(blend));
        self.shadow_proxy(node, MeshMaterial3d(node.material.clone()));
    }

    /// Blend materials can't be bindless (see [BlendCache]), so each is its own bind group, and every shadow cascade
    /// would switch between them: at four cascades that cost a third of the frame rate. Instead the blended mesh
    /// casts no shadow, and a copy with the original bindless material that only the sun sees ([SHADOW_LAYER])
    /// casts it. It inherits the mesh's visibility.
    fn shadow_proxy(&mut self, node: &ZoneNode, material: impl Bundle) {
        self.commands.entity(node.entity).insert(NotShadowCaster);
        self.commands.spawn((
            ShadowProxy,
            node.mesh.clone(),
            material,
            RenderLayers::layer(SHADOW_LAYER),
            casters::Caster(node.name.to_string()),
            node.zone,
            ChildOf(node.entity),
        ));
    }
}

fn apply_unlit(
    unlit: Res<Unlit>,
    surfaces: Query<&MapSurface, With<ZoneMesh>>,
    mut materials: MapMaterials,
) {
    for surface in &surfaces {
        materials.edit(surface, |mat| mat.unlit = unlit.0);
    }
    for (_, mat) in materials.flowing.iter_mut() {
        mat.base.unlit = unlit.0;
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
    for _ in materials.flowing.iter_mut() {}
}
