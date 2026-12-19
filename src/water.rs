//! Still water (rivers, the harbour, pools): a transmissive extension of `StandardMaterial` drawn by `water.wesl`.
//! Procedural waves drifting with the flow, Fresnel, the bed seen through the water (refracted, fading to the water's
//! colour with depth), screen-space reflections, and the sun's glints and shadows.
//!
//! Transmissive materials draw after the opaque ones and skip the depth prepass, so the shader reads the scene behind
//! the water (`view_transmission_texture`) and the bed's depth (the camera's `DepthPrepass`).
//!
//! Sloped water (fountains, falls): [`FlowMaterial`], drawn by `water_flow.wesl`: the game's two normal maps scrolled
//! by its flow constants (bent by its flow map), its colours, the scene behind refracted through a thin body.
//!
//! [`WaterQuality`] (menu: Display > Graphics > Water): Low skips both shaders' screen-space reflections, leaving the sky's.

use bevy::{
    asset::embedded_asset,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
};
use serde::Deserialize;

pub type WaterMaterial = ExtendedMaterial<StandardMaterial, Water>;
pub type FlowMaterial = ExtendedMaterial<StandardMaterial, Flow>;

const SHADER: &str = "embedded://thpg_fpv/water.wesl";
const FLOW_SHADER: &str = "embedded://thpg_fpv/water_flow.wesl";

/// Light lost per metre through the water (red, green, blue): a murky green river, about a metre of visibility.
const EXTINCTION: Vec3 = Vec3::new(1.5, 0.85, 0.95);
/// Colour of the light the water scatters back (its own colour where deep).
const SCATTER: Vec3 = Vec3::new(0.018, 0.034, 0.03);
/// Screen-space offset of the refracted bed per unit of wave slope.
const REFRACTION: f32 = 0.035;
/// Wave slope per octave.
const WAVES: f32 = 0.04;
/// Flow speed (metres per second) of long water (rivers) and of the rest (the harbour, pools).
const RIVER_FLOW: f32 = 0.55;
const POOL_FLOW: f32 = 0.08;

pub fn plugin(app: &mut App) {
    embedded_asset!(app, "water.wesl");
    embedded_asset!(app, "water_flow.wesl");
    app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
        .add_plugins(MaterialPlugin::<FlowMaterial>::default())
        .init_resource::<WaterQuality>()
        .add_systems(
            Update,
            apply_quality.run_if(resource_changed::<WaterQuality>),
        );
}

/// Water quality; the pause menu edits it. High adds screen-space reflections (a 32-step ray march per pixel).
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WaterQuality {
    Low,
    #[default]
    High,
}

impl WaterQuality {
    fn reflections(self) -> f32 {
        match self {
            WaterQuality::Low => 0.0,
            WaterQuality::High => 1.0,
        }
    }
}

fn apply_quality(
    quality: Res<WaterQuality>,
    mut materials: ResMut<Assets<WaterMaterial>>,
    mut flowing: ResMut<Assets<FlowMaterial>>,
) {
    for (_, material) in materials.iter_mut() {
        material.extension.params.flow.w = quality.reflections();
    }
    for (_, material) in flowing.iter_mut() {
        material.extension.params.ssr.x = quality.reflections();
    }
}

#[derive(ShaderType, Clone, Copy, Debug, Default, Reflect)]
pub struct WaterParams {
    /// extinction per metre (rgb), refraction strength
    extinction: Vec4,
    /// scattered colour (rgb), wave slope per octave
    scatter: Vec4,
    /// flow direction (xz), flow speed (m/s), screen-space reflections on (1) / off (0)
    flow: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct Water {
    #[uniform(100)]
    params: WaterParams,
}

impl MaterialExtension for Water {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

/// The game's flowing water shaders' constants (converter extras `water`).
#[derive(Deserialize)]
pub struct FlowExtras {
    flow: [f32; 4],
    bump: [f32; 2],
    offset: f32,
    colour0: [f32; 3],
    colour1: [f32; 3],
    alpha: f32,
    /// the flow map, relative to the zone's folder
    pub flow_map: Option<String>,
}

impl Default for FlowExtras {
    /// For water the converter has no constants for: slow, gentle, the converter's water colour.
    fn default() -> Self {
        Self {
            flow: [0.01, -0.05, 0.02, 0.1],
            bump: [0.25, 0.25],
            offset: 0.0,
            colour0: [0.02, 0.045, 0.05],
            colour1: [0.05, 0.08, 0.08],
            alpha: 0.9,
            flow_map: None,
        }
    }
}

/// A material's flowing water constants, if the converter wrote them.
pub fn flow_extras(extras: Option<&str>) -> Option<FlowExtras> {
    #[derive(Deserialize)]
    struct Extras {
        water: FlowExtras,
    }
    serde_json::from_str::<Extras>(extras?)
        .ok()
        .map(|e| e.water)
}

#[derive(ShaderType, Clone, Copy, Debug, Default, Reflect)]
pub struct FlowParams {
    /// velocities of the two normal map samples (UV per second): first xy, second zw
    flow: Vec4,
    /// bump of each sample, flow map offset scale, flow map present (1) / absent (0)
    bump: Vec4,
    /// facing colour (rgb), alpha
    facing: Vec4,
    /// grazing colour (rgb), unused
    grazing: Vec4,
    /// screen-space reflections on (1) / off (0)
    ssr: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct Flow {
    #[uniform(100)]
    params: FlowParams,
    #[texture(101)]
    #[sampler(102)]
    normal: Option<Handle<Image>>,
    #[texture(103)]
    #[sampler(104)]
    flow_map: Option<Handle<Image>>,
}

impl MaterialExtension for Flow {
    fn fragment_shader() -> ShaderRef {
        FLOW_SHADER.into()
    }
}

/// The flowing water material of a sloped or small water mesh, from its glTF material (normal map, faces) and the
/// game's constants. Facing the camera its body is `colour1` (the game's darker colour), at grazing angles `colour0`.
pub fn flow_material(
    gltf: &StandardMaterial,
    extras: &FlowExtras,
    flow_map: Option<Handle<Image>>,
    quality: WaterQuality,
) -> FlowMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            // vertex alpha: the sheets' soft edges
            alpha_mode: AlphaMode::Blend,
            // puts it in the transmissive phase, which can read the scene behind it
            specular_transmission: 1.0,
            double_sided: gltf.double_sided,
            cull_mode: gltf.cull_mode,
            ..default()
        },
        extension: Flow {
            params: FlowParams {
                flow: Vec4::from(extras.flow),
                bump: Vec4::new(
                    extras.bump[0],
                    extras.bump[1],
                    extras.offset,
                    if flow_map.is_some() { 1.0 } else { 0.0 },
                ),
                facing: Vec3::from(extras.colour1).extend(extras.alpha),
                grazing: Vec3::from(extras.colour0).extend(0.0),
                ssr: Vec4::new(quality.reflections(), 0.0, 0.0, 0.0),
            },
            normal: gltf.normal_map_texture.clone(),
            flow_map,
        },
    }
}

/// A mesh's size along each axis.
fn size(mesh: &Mesh) -> Option<Vec3> {
    let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let (lo, hi) = p
        .iter()
        .map(|&v| Vec3::from(v))
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    (lo.x <= hi.x).then_some(hi - lo)
}

/// Whether a mesh is still water: nearly level (its rise under 5% of its width).
pub fn is_level(mesh: &Mesh) -> bool {
    size(mesh).is_some_and(|s| s.y <= 0.05 * s.x.max(s.z))
}

/// The water material of a level mesh: it flows along its longer side (a river) or barely (wide water).
pub fn material(mesh: &Mesh, quality: WaterQuality) -> WaterMaterial {
    let size = size(mesh).unwrap_or(Vec3::ONE);
    let (dir, long) = if size.x >= size.z {
        (Vec2::X, size.x > 2.0 * size.z)
    } else {
        (Vec2::Y, size.z > 2.0 * size.x)
    };
    let speed = if long { RIVER_FLOW } else { POOL_FLOW };
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 0.2,
            // F0 0.02, water's
            reflectance: 0.35,
            // puts it in the transmissive phase, which can read the scene behind it; the shader does the rest
            specular_transmission: 1.0,
            ..default()
        },
        extension: Water {
            params: WaterParams {
                extinction: EXTINCTION.extend(REFRACTION),
                scatter: SCATTER.extend(WAVES),
                flow: Vec4::new(dir.x, dir.y, speed, quality.reflections()),
            },
        },
    }
}
