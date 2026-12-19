//! Still water (rivers, the harbour, pools): a transmissive extension of `StandardMaterial` drawn by `water.wesl`.
//! Procedural waves drifting with the flow, Fresnel, the bed seen through the water (refracted, fading to the water's
//! colour with depth), screen-space reflections, and the sun's glints and shadows.
//!
//! Transmissive materials draw after the opaque ones and skip the depth prepass, so the shader reads the scene behind
//! the water (`view_transmission_texture`) and the bed's depth (the camera's `DepthPrepass`).
//!
//! Sloped water (fountains, waterfalls) keeps the converter's plain material (see `world.rs`).
//!
//! [`WaterQuality`] (menu: Display > Graphics > Water): Low skips the screen-space reflections, leaving the sky's.

use bevy::{
    asset::embedded_asset,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
};

pub type WaterMaterial = ExtendedMaterial<StandardMaterial, Water>;

const SHADER: &str = "embedded://thpg_fpv/water.wesl";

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
    app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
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

fn apply_quality(quality: Res<WaterQuality>, mut materials: ResMut<Assets<WaterMaterial>>) {
    for (_, material) in materials.iter_mut() {
        material.extension.params.flow.w = quality.reflections();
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
