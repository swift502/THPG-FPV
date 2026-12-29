//! Still water (rivers, the harbour, pools): a transmissive extension of `StandardMaterial` drawn by `water.wesl`.
//! Procedural waves drifting with the flow, Fresnel, the bed seen through the water (refracted, fading to the water's
//! colour with depth), screen-space reflections, and the sun's glints and shadows.
//!
//! Transmissive materials draw after the opaque ones and skip the depth prepass, so the shader reads the scene behind
//! the water (`view_transmission_texture`) and the bed's depth (the camera's `DepthPrepass`).
//!
//! Sloped water (fountains, falls): [`FlowMaterial`], drawn by `water_flow.wesl`: the game's two normal maps scrolled
//! by its flow constants (bent by its flow map) over the refracted scene behind. It is in the lightmap, whose sky
//! visibility dims the reflected sky under a roof.
//!
//! Puddles (`data/tags/puddles.json`, see `world::tags`) are still water too: a pool's slow waves, but clear and in the
//! lightmap, which other still water isn't.
//!
//! [`WaterQuality`] (menu: Graphics > Water): Low skips both shaders' screen-space reflections, leaving the sky's.

use bevy::{
    mesh::VertexAttributeValues,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
};
use serde::Deserialize;

use crate::shaders;

pub type WaterMaterial = ExtendedMaterial<StandardMaterial, Water>;
pub type FlowMaterial = ExtendedMaterial<StandardMaterial, Flow>;

/// Marks a puddle's mesh: the lightmap takes it in.
#[derive(Component)]
pub struct Puddle;

/// Light lost per metre through the water (red, green, blue): a murky green river, about a metre of visibility.
const EXTINCTION: Vec3 = Vec3::new(1.5, 0.85, 0.95);
/// Colour of the light the water scatters back (its own colour where deep).
const SCATTER: Vec3 = Vec3::new(0.018, 0.034, 0.03);
/// Tint of the bed under a puddle, `water_flow.wesl`'s.
const PUDDLE_TINT: Vec3 = Vec3::new(0.92, 0.97, 1.0);
/// Screen-space offset of the refracted bed per unit of wave slope.
const REFRACTION: f32 = 0.035;
/// Wave slope per octave.
const WAVES: f32 = 0.04;
/// Flow speed (metres per second) of long water (rivers) and of the rest (the harbour, pools).
const RIVER_FLOW: f32 = 0.55;
const POOL_FLOW: f32 = 0.08;

pub fn plugin(app: &mut App) {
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
    /// tint of the scene behind (rgb), whatever the depth
    tint: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct Water {
    #[uniform(100)]
    params: WaterParams,
}

impl MaterialExtension for Water {
    fn fragment_shader() -> ShaderRef {
        shaders::WATER.into()
    }
}

/// The game's flowing water shaders' constants (converter extras `water`).
#[derive(Deserialize)]
pub struct FlowExtras {
    flow: [f32; 4],
    bump: [f32; 2],
    offset: f32,
    /// the flow map, relative to the zone's folder
    pub flow_map: Option<String>,
}

impl Default for FlowExtras {
    /// For water the converter has no constants for: slow and gentle.
    fn default() -> Self {
        Self {
            flow: [0.01, -0.05, 0.02, 0.1],
            bump: [0.25, 0.25],
            offset: 0.0,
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
    /// screen-space reflections on (1) / off (0), sign of the velocities on level parts ([`level_reversed`])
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
        shaders::WATER_FLOW.into()
    }
}

/// The flowing water material of a sloped or small water mesh, from its glTF material (normal map, faces) and the
/// game's constants.
pub fn flow_material(
    gltf: &StandardMaterial,
    extras: &FlowExtras,
    flow_map: Option<Handle<Image>>,
    reversed: bool,
    quality: WaterQuality,
) -> FlowMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            // water's; `F0` in the shader must match
            reflectance: 0.35,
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
                ssr: Vec4::new(
                    quality.reflections(),
                    if reversed { -1.0 } else { 1.0 },
                    0.0,
                    0.0,
                ),
            },
            normal: gltf.normal_map_texture.clone(),
            flow_map,
        },
    }
}

/// Whether a flowing mesh's level parts scroll against the game's velocities: the way nearly all of its slopes need to
/// run downhill (the shader's `downhill`), so a pool flows on from the fall that feeds it.
pub fn level_reversed(mesh: &Mesh, extras: &FlowExtras) -> bool {
    let (Some(positions), Some(VertexAttributeValues::Float32x2(uvs)), Some(indices)) = (
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3()),
        mesh.attribute(Mesh::ATTRIBUTE_UV_0),
        mesh.indices(),
    ) else {
        return false;
    };
    let [ax, ay, bx, by] = extras.flow;
    let velocity = Vec2::new(ax + bx, ay + by).normalize_or_zero();
    let indices: Vec<_> = indices.iter().collect();
    // the slopes' areas, by whether the velocity runs up or down them
    let (mut up, mut down) = (0.0, 0.0);
    for &[a, b, c] in indices.as_chunks::<3>().0 {
        let edge = |i: usize| Vec3::from(positions[i]) - Vec3::from(positions[a]);
        let uv = |i: usize| Vec2::from(uvs[i]) - Vec2::from(uvs[a]);
        let (e1, e2, d1, d2) = (edge(b), edge(c), uv(b), uv(c));
        let det = d1.perp_dot(d2);
        if det == 0.0 {
            continue;
        }
        let du = ((e1 * d2.y - e2 * d1.y) / det).normalize_or_zero();
        let dv = ((e2 * d1.x - e1 * d2.x) / det).normalize_or_zero();
        let rise = velocity.x * du.y + velocity.y * dv.y;
        let area = e1.cross(e2).length();
        if rise > 0.1 {
            up += area;
        } else if rise < -0.1 {
            down += area;
        }
    }
    // sampling at uv + velocity * t moves the pattern along -velocity
    down > 2.0 * up
}

/// A mesh's size along each axis.
fn size(mesh: &Mesh) -> Option<Vec3> {
    let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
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
    still(dir, if long { RIVER_FLOW } else { POOL_FLOW }, quality)
}

/// A puddle's water: a pool's slow waves, but clear, without a colour of its own.
pub fn puddle_material(quality: WaterQuality) -> WaterMaterial {
    let mut material = still(Vec2::X, POOL_FLOW, quality);
    let params = &mut material.extension.params;
    params.extinction = Vec3::ZERO.extend(REFRACTION);
    params.scatter = Vec3::ZERO.extend(WAVES);
    params.tint = PUDDLE_TINT.extend(0.0);
    material
}

fn still(dir: Vec2, speed: f32, quality: WaterQuality) -> WaterMaterial {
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
                tint: Vec4::ONE,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use bevy::{
        asset::RenderAssetUsages,
        mesh::{Indices, PrimitiveTopology},
    };

    use super::*;

    #[test]
    fn a_pool_flows_on_from_its_fall() {
        // a fall 2 m down, then a pool 2 m out, U growing along both
        let path = [[0.0, 2.0], [0.0, 0.0], [2.0, 0.0]];
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        for (i, [x, y]) in path.into_iter().enumerate() {
            for z in [0.0, 1.0] {
                positions.push([x, y, z]);
                uvs.push([i as f32, z]);
            }
        }
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32(vec![0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4]));
        let reversed = |u| {
            let flow = [u, 0.0, u, 0.0];
            level_reversed(
                &mesh,
                &FlowExtras {
                    flow,
                    ..Default::default()
                },
            )
        };
        assert!(reversed(0.3));
        assert!(!reversed(-0.3));
    }
}
