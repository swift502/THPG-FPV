//! The game's layered materials: a base texture plus up to three layers lerped
//! over it through mask textures and vertex alpha, each on its own UV set,
//! scale and tint. The converter writes the recipe into the glTF material
//! extras (`thpg_layers`); `world.rs` replaces such meshes' `StandardMaterial`
//! with this extension of it ([`LayeredCache::material`]), drawn by `layers.wesl`.
//!
//! Cut-outs with matching prepass alpha tests use the prepass depth to reject holes before shading.
//! Also the non-bindless wrapper blended materials draw through ([`Unbindless`], [`BlendCache`]), and the glTF
//! extras flags.

use std::collections::HashMap;

use bevy::{
    image::{ImageLoaderSettings, ImageSampler},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{
        ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
        MeshPipelineKey,
    },
    prelude::*,
    render::render_resource::{
        AsBindGroup, CompareFunction, RenderPipelineDescriptor, ShaderType,
        SpecializedMeshPipelineError,
    },
    shader::ShaderRef,
};
use serde::Deserialize;

use crate::{shaders, world::Anisotropy};

pub type LayeredMaterial = ExtendedMaterial<StandardMaterial, Layers>;
pub type BlendLayered = ExtendedMaterial<LayeredMaterial, Unbindless>;
pub type BlendStandard = ExtendedMaterial<StandardMaterial, Unbindless>;

pub fn plugin(app: &mut App) {
    app.add_plugins((
        MaterialPlugin::<LayeredMaterial>::default(),
        MaterialPlugin::<BlendLayered>::default(),
        MaterialPlugin::<BlendStandard>::default(),
    ))
    .init_resource::<LayeredCache>()
    .init_resource::<BlendCache>();
}

/// Whether a glTF material's extras set `name` to true.
pub fn flag(extras: Option<&str>, name: &str) -> bool {
    extras
        .and_then(|e| serde_json::from_str::<serde_json::Value>(e).ok())
        .is_some_and(|v| v[name] == true)
}

/// Whether a glTF material's extras ask for depth writes.
pub fn depth_write(extras: Option<&str>) -> bool {
    flag(extras, "depth_write")
}

/// Blended surfaces draw one at a time, sorted by depth, so consecutive draws
/// rarely share a material. Each switch to a bindless material's bind group
/// makes wgpu track every texture in its slab (up to thousands), per draw,
/// every frame: hundreds of blended draws made the app CPU bound. Wrapped in
/// this empty, non-bindless extension, a material gets a small bind group of
/// its own instead, and draws the same.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
#[bind_group_data(UnbindlessKey)]
pub struct Unbindless {
    /// writes depth, as the game's blended materials with an alpha test do (glTF extras `depth_write`)
    pub depth_write: bool,
}

#[repr(C)]
#[derive(Eq, PartialEq, Hash, Copy, Clone)]
pub struct UnbindlessKey {
    depth_write: bool,
}

impl From<&Unbindless> for UnbindlessKey {
    fn from(u: &Unbindless) -> Self {
        Self {
            depth_write: u.depth_write,
        }
    }
}

impl MaterialExtension for Unbindless {
    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key.bind_group_data.depth_write
            && let Some(depth) = &mut descriptor.depth_stencil
        {
            depth.depth_write_enabled = Some(true);
        }
        Ok(())
    }
}

/// The non-bindless copy of each blended material, so meshes sharing one still share its copy.
#[derive(Resource, Default)]
pub struct BlendCache {
    layered: HashMap<AssetId<LayeredMaterial>, Handle<BlendLayered>>,
    standard: HashMap<AssetId<StandardMaterial>, Handle<BlendStandard>>,
}

type Blend<M> = ExtendedMaterial<M, Unbindless>;

impl BlendCache {
    pub fn layered(
        &mut self,
        handle: &Handle<LayeredMaterial>,
        material: &LayeredMaterial,
        depth_write: bool,
        assets: &mut Assets<BlendLayered>,
    ) -> Handle<BlendLayered> {
        unbindless(&mut self.layered, handle, material, depth_write, assets)
    }

    pub fn standard(
        &mut self,
        handle: &Handle<StandardMaterial>,
        material: &StandardMaterial,
        depth_write: bool,
        assets: &mut Assets<BlendStandard>,
    ) -> Handle<BlendStandard> {
        unbindless(&mut self.standard, handle, material, depth_write, assets)
    }
}

fn unbindless<M: Material + Clone>(
    cache: &mut HashMap<AssetId<M>, Handle<Blend<M>>>,
    handle: &Handle<M>,
    material: &M,
    depth_write: bool,
    assets: &mut Assets<Blend<M>>,
) -> Handle<Blend<M>> {
    cache
        .entry(handle.id())
        .or_insert_with(|| {
            assets.add(ExtendedMaterial {
                base: material.clone(),
                extension: Unbindless { depth_write },
            })
        })
        .clone()
}

#[derive(ShaderType, Clone, Copy, Debug, Default, Reflect)]
pub struct LayerParams {
    /// uv set, scale, clamp bits, alpha mask clamp bits
    base: Vec4,
    /// rgb tint, alpha value
    base_tint: Vec4,
    /// texture alpha?, vertex alpha?, mask uv set (< 0: none), mask scale
    alpha: Vec4,
    /// mask channels: alpha mask, layer 0, 1, 2
    channels: Vec4,
    /// per layer: uv set, scale, kind ([`LayerKind`]), clamp bits (colour + 4 * mask)
    layer: [Vec4; 3],
    /// per layer: rgb tint, alpha value
    tint: [Vec4; 3],
    /// per layer: as `alpha`
    layer_alpha: [Vec4; 3],
    /// normal map: uv set, scale, enabled; w: glass
    normal: Vec4,
    /// the base UV animation (running water sheets), U then V: velocity, amplitude, frequency, phase
    wibble: [Vec4; 2],
}

/// How a layer combines, as `layers.wesl` reads it (0: unused).
#[derive(Clone, Copy)]
enum LayerKind {
    /// lerped over the colour by its weight
    Colour = 1,
    /// a glazing shader's reflection (see [`Layer::glaze`])
    Glaze = 2,
    /// a colour layer whose weight also adds to alpha (see [`Layer::solid`])
    Solid = 3,
}

/// Bindless, like `StandardMaterial`, so the many layered materials batch
/// instead of each needing its own bind group and draw. Index table slots
/// 50-68 (binding 100), parameters in an array at binding 101; without bindless
/// support the same numbers are the bindings.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
#[bind_group_data(LayersKey)]
#[data(50, LayerParams, binding_array(101))]
#[bindless(index_table(range(50..69), binding(100)))]
pub struct Layers {
    match_depth: bool,
    params: LayerParams,
    #[texture(51)]
    #[sampler(52)]
    base: Option<Handle<Image>>,
    #[texture(53)]
    #[sampler(54)]
    layer0: Option<Handle<Image>>,
    #[texture(55)]
    #[sampler(56)]
    mask0: Option<Handle<Image>>,
    #[texture(57)]
    #[sampler(58)]
    layer1: Option<Handle<Image>>,
    #[texture(59)]
    #[sampler(60)]
    mask1: Option<Handle<Image>>,
    #[texture(61)]
    #[sampler(62)]
    layer2: Option<Handle<Image>>,
    #[texture(63)]
    #[sampler(64)]
    mask2: Option<Handle<Image>>,
    #[texture(65)]
    #[sampler(66)]
    alpha_mask: Option<Handle<Image>>,
    #[texture(67)]
    #[sampler(68)]
    normal: Option<Handle<Image>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct LayersKey {
    match_depth: bool,
}

impl From<&Layers> for LayersKey {
    fn from(layers: &Layers) -> Self {
        Self {
            match_depth: layers.match_depth,
        }
    }
}

impl Layers {
    /// The texture carrying the surface's colour.
    pub fn albedo_texture(&self) -> Option<&Handle<Image>> {
        self.base.as_ref().or(self.layer0.as_ref())
    }

    pub fn albedo_tint(&self) -> Vec3 {
        self.params.base_tint.truncate()
    }

    /// The textures it samples (for waiting until they've loaded).
    pub fn images(&self) -> impl Iterator<Item = &Handle<Image>> {
        [
            &self.base,
            &self.layer0,
            &self.mask0,
            &self.layer1,
            &self.mask1,
            &self.layer2,
            &self.mask2,
            &self.alpha_mask,
            &self.normal,
        ]
        .into_iter()
        .flatten()
    }
}

impl From<&Layers> for LayerParams {
    fn from(layers: &Layers) -> Self {
        layers.params
    }
}

impl MaterialExtension for Layers {
    fn vertex_shader() -> ShaderRef {
        shaders::LAYERS.into()
    }

    fn fragment_shader() -> ShaderRef {
        shaders::LAYERS.into()
    }

    /// The cut-out, in the camera's depth prepass and the shadow pass.
    fn prepass_fragment_shader() -> ShaderRef {
        shaders::LAYERS_PREPASS.into()
    }

    /// One-sided materials cull their back faces except in the sun's shadow pass (the only one with unclipped
    /// orthographic depth), so walls of roofless buildings and one-sided shells still cast shadows from the side
    /// facing away. The camera's depth prepass culls as the main pass does.
    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key
            .mesh_key
            .contains(MeshPipelineKey::UNCLIPPED_DEPTH_ORTHO)
        {
            descriptor.primitive.cull_mode = None;
        }
        // A hole in a leaf card is closer than the depth behind it. Reject it before
        // shading, but only where the depth prepass ran the same alpha test.
        if key.bind_group_data.match_depth
            && key.mesh_key.contains(MeshPipelineKey::DEPTH_PREPASS)
            && !descriptor
                .vertex
                .shader_defs
                .contains(&"PREPASS_PIPELINE".into())
            && let Some(depth) = &mut descriptor.depth_stencil
        {
            depth.depth_compare = Some(CompareFunction::Equal);
            depth.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

/// The converter's `thpg_layers` extras.
#[derive(Deserialize)]
struct Recipe {
    base: Source,
    alpha: Alpha,
    layers: Vec<Layer>,
    normal: Option<NormalMap>,
    /// the base's UV animation: [velU, ampU, freqU, phaseU, velV, ampV, freqV, phaseV]
    wibble: Option<[f32; 8]>,
    #[serde(default)]
    glass: bool,
}

#[derive(Deserialize)]
struct NormalMap {
    tex: String,
    uv: u32,
    scale: f32,
}

#[derive(Deserialize)]
struct Source {
    tex: String,
    uv: u32,
    scale: f32,
    #[serde(default = "white")]
    tint: [f32; 3],
    /// the game's address mode: bit 0 clamps U, bit 1 V (otherwise wrap)
    #[serde(default)]
    clamp: u32,
}

#[derive(Deserialize)]
struct Mask {
    tex: String,
    uv: u32,
    scale: f32,
    channel: u32,
    #[serde(default)]
    clamp: u32,
}

#[derive(Deserialize)]
struct Alpha {
    tex: bool,
    vc: bool,
    value: f32,
    mask: Option<Mask>,
}

impl Alpha {
    /// texture alpha?, vertex alpha?, mask uv set (< 0: none), mask scale
    fn params(&self) -> Vec4 {
        let (uv, scale) = self
            .mask
            .as_ref()
            .map_or((-1.0, 1.0), |m| (m.uv as f32, m.scale));
        Vec4::new(self.tex as u32 as f32, self.vc as u32 as f32, uv, scale)
    }

    fn mask_clamp(&self) -> u32 {
        self.mask.as_ref().map_or(0, |m| m.clamp)
    }

    fn mask_channel(&self) -> f32 {
        self.mask.as_ref().map_or(0, |m| m.channel) as f32
    }
}

#[derive(Deserialize)]
struct Layer {
    #[serde(flatten)]
    source: Source,
    alpha: Alpha,
    /// a glazing shader's reflection: leaves the colour, its mask marks the glass (alpha ? (2 - mask))
    #[serde(default)]
    glaze: bool,
    /// its weight also adds to alpha (a glazing shader's wall over the glass)
    #[serde(default)]
    solid: bool,
}

#[derive(Deserialize)]
struct Extras {
    thpg_layers: Recipe,
}

fn white() -> [f32; 3] {
    [1.0; 3]
}

/// Loads a zone's layer textures: linear (masks must stay linear; the shader decodes colours), with the map's
/// sampler.
pub struct TextureLoader<'a> {
    pub asset_server: &'a AssetServer,
    /// The folder the zone's glTF files are in, which texture paths are relative to.
    pub dir: &'a str,
    pub anisotropy: Anisotropy,
}

impl TextureLoader<'_> {
    pub(crate) fn load(&self, tex: &str) -> Handle<Image> {
        let anisotropy = self.anisotropy;
        self.asset_server
            .load_builder()
            .with_settings(move |s: &mut ImageLoaderSettings| {
                s.is_srgb = false;
                s.sampler = ImageSampler::Descriptor(crate::world::sampler(anisotropy));
            })
            .load(format!("{}/{tex}", self.dir))
    }
}

/// Layered materials already built, keyed by zone folder, glTF material name and
/// recipe, so every instance of a glTF scene (and every mesh using the
/// material) shares one material asset and batches with the others.
#[derive(Resource, Default)]
pub struct LayeredCache(HashMap<(String, String, String, u32), Option<Handle<LayeredMaterial>>>);

impl LayeredCache {
    /// The layered material for a glTF material (`base`, named `name`) whose extras carry a recipe, or None.
    pub fn material(
        &mut self,
        textures: &TextureLoader,
        name: &str,
        extras: &str,
        base: Option<&StandardMaterial>,
        depth_bias: f32,
        assets: &mut Assets<LayeredMaterial>,
    ) -> Option<Handle<LayeredMaterial>> {
        let key = (
            textures.dir.to_string(),
            name.to_string(),
            extras.to_string(),
            depth_bias.to_bits(),
        );
        self.0
            .entry(key)
            .or_insert_with(|| {
                let recipe = serde_json::from_str::<Extras>(extras).ok()?.thpg_layers;
                let base = StandardMaterial {
                    depth_bias,
                    ..base?.clone()
                };
                Some(assets.add(build(base, recipe, textures)))
            })
            .clone()
    }
}

/// The layered material: `base` with the recipe's textures and parameters.
fn build(mut base: StandardMaterial, r: Recipe, textures: &TextureLoader) -> LayeredMaterial {
    let load = |tex: &str| textures.load(tex);
    let mut params = LayerParams {
        base: Vec4::new(
            r.base.uv as f32,
            r.base.scale,
            r.base.clamp as f32,
            r.alpha.mask_clamp() as f32,
        ),
        base_tint: Vec3::from(r.base.tint).extend(r.alpha.value),
        alpha: r.alpha.params(),
        channels: Vec4::new(r.alpha.mask_channel(), 0.0, 0.0, 0.0),
        ..default()
    };
    let mut ext = Layers {
        // The depth shader has two UV sets, a repeating mask sampler and no glazing layers.
        match_depth: matches!(base.alpha_mode, AlphaMode::Mask(_))
            && (!r.alpha.tex || r.base.uv <= 1)
            && r.alpha
                .mask
                .as_ref()
                .is_none_or(|m| m.uv <= 1 && m.clamp == 0)
            && r.layers.iter().all(|l| !l.solid && !l.glaze),
        base: Some(load(&r.base.tex)),
        alpha_mask: r.alpha.mask.as_ref().map(|m| load(&m.tex)),
        normal: r.normal.as_ref().map(|n| load(&n.tex)),
        ..default()
    };
    if let Some(n) = &r.normal {
        params.normal = Vec4::new(n.uv as f32, n.scale, 1.0, 0.0);
    }
    params.normal.w = f32::from(u8::from(r.glass));
    if let Some(w) = r.wibble {
        params.wibble = [Vec4::from_slice(&w[..4]), Vec4::from_slice(&w[4..])];
    }
    for (i, l) in r.layers.iter().take(3).enumerate() {
        let kind = if l.glaze {
            LayerKind::Glaze
        } else if l.solid {
            LayerKind::Solid
        } else {
            LayerKind::Colour
        };
        params.layer[i] = Vec4::new(
            l.source.uv as f32,
            l.source.scale,
            kind as u32 as f32,
            (l.source.clamp + 4 * l.alpha.mask_clamp()) as f32,
        );
        params.tint[i] = Vec3::from(l.source.tint).extend(l.alpha.value);
        params.layer_alpha[i] = l.alpha.params();
        params.channels[i + 1] = l.alpha.mask_channel();
        let tex = Some(load(&l.source.tex));
        let mask = l.alpha.mask.as_ref().map(|m| load(&m.tex));
        match i {
            0 => (ext.layer0, ext.mask0) = (tex, mask),
            1 => (ext.layer1, ext.mask1) = (tex, mask),
            _ => (ext.layer2, ext.mask2) = (tex, mask),
        }
    }
    ext.params = params;
    // the shader computes the base colour itself
    base.base_color = Color::WHITE;
    base.base_color_texture = None;
    base.normal_map_texture = None;
    base.occlusion_texture = None;
    ExtendedMaterial {
        base,
        extension: ext,
    }
}
