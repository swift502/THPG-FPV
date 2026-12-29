//! The map meshes' final materials. As each zone scene loads, its meshes get theirs: layered
//! ([`crate::render::layers`]), still or flowing water ([`crate::render::water`]), puddles
//! ([`crate::render::puddles`]), foliage, or the plain glTF one. [`MapSurface`] is what a mesh ends up with,
//! [`MapMaterials`] reads and changes them. Also the unlit view ([`Unlit`]) and texture filtering ([`Anisotropy`]).

use std::collections::HashMap;

use bevy::{
    camera::visibility::RenderLayers,
    ecs::system::{EntityCommands, SystemParam},
    gltf::{DefaultGltfImageSampler, GltfMaterialExtras, GltfMaterialName},
    image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    light::{NotShadowCaster, TransmittedShadowReceiver},
    prelude::*,
    world_serialization::WorldInstanceReady,
};

use super::{
    Occluder, SHADOW_LAYER, SPINNING, ShadowProxy, Spin, ZoneDir, ZoneMesh, ZoneName, casters, wind,
};
use crate::render::{
    layers::{
        self, BlendCache, BlendLayered, BlendStandard, LayeredCache, LayeredMaterial, Layers,
        TextureLoader,
    },
    puddles::{Puddle, Puddles},
    water::{self, FlowMaterial, WaterMaterial, WaterQuality},
};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Unlit>()
        .init_resource::<Anisotropy>()
        .add_systems(
            Update,
            apply_anisotropy.run_if(resource_changed::<Anisotropy>),
        );
}

/// Shows the map unlit, to check textures without lighting: `THPG_UNLIT=1`, for the whole run.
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

/// Foliage (the converter marks it, extras `foliage`): its normals are its plant's (see `convert::foliage`), so it
/// draws without specular and both faces with the same normal; this much light passes through from behind.
const FOLIAGE_TRANSMISSION: f32 = 0.35;

/// Depth bias of every LOD shell material, so where a shell and full detail overlap (both drawn), full detail wins.
/// Depth is reverse-Z float, so a constant bias moves a surface by a share of its distance: about 0.5% here. Not
/// applied in shadow passes (`bevy_pbr` patch).
const LOD_DEPTH_BIAS: f32 = -40_000.0;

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
pub(super) fn prepare_zone_meshes(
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

/// A flowing water material: zone folder, glTF material name and LOD, and whether level parts run reversed.
type FlowKey = (String, String, bool, bool);

#[derive(SystemParam)]
pub(super) struct MeshSetup<'w, 's> {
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
    flow_cache: Local<'s, HashMap<FlowKey, Handle<FlowMaterial>>>,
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

    /// Gives the mesh a water material, which casts no shadow.
    fn water<M: Material>(&mut self, node: &ZoneNode, material: Handle<M>) -> EntityCommands<'_> {
        let mut mesh = self.commands.entity(node.entity);
        mesh.remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(material), NotShadowCaster));
        mesh
    }

    /// Swaps in the water material if the mesh is level.
    fn still_water(&mut self, node: &ZoneNode) -> bool {
        let Some(mesh) = self.meshes.get(&node.mesh.0).filter(|m| water::is_level(m)) else {
            return false;
        };
        let mut material = water::material(mesh, *self.water_quality);
        material.base.depth_bias = node.depth_bias();
        let material = self.materials.water.add(material);
        self.water(node, material);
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
        self.water(node, handle);
    }

    /// Swaps in a puddle's material.
    fn puddle(&mut self, node: &ZoneNode) {
        let mut material = water::puddle_material(*self.water_quality);
        material.base.depth_bias = node.depth_bias();
        material.base.unlit = self.unlit.0;
        let material = self.materials.water.add(material);
        self.water(node, material).insert(Puddle);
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
