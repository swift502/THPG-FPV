//! Water jets: the game's particle emitters (the converter's `particles.json`), drawn by `particles.wesl`.
//!
//! One mesh per emitter, a quad per particle it can have alive. The vertex shader works each particle's state out
//! from the time, so nothing is updated on the CPU. Columns (hardly any spread) are upright cards turned to the
//! camera, the rest face it. Lit by the sun and its shadows; they cast none and are not in the lightmap or collision.

use bevy::{
    asset::RenderAssetUsages,
    camera::{primitives::Aabb, visibility::NoAutoAabb},
    light::NotShadowCaster,
    mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology},
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::render_resource::{
        AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
    },
    shader::ShaderRef,
};
use serde::Deserialize;

use crate::{
    paths, shaders,
    world::{ZoneMesh, ZoneName},
};

/// Spread (degrees) up to which an emitter is a column.
const COLUMN: f32 = 5.0;

pub fn plugin(app: &mut App) {
    app.add_plugins(MaterialPlugin::<ParticleMaterial>::default())
        .add_systems(Startup, spawn)
        .add_systems(
            PostUpdate,
            follow_zones
                .after(crate::world::zones::apply)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

/// An entry of `particles.json`, see the converter's `particles`.
#[derive(Deserialize)]
struct Emitter {
    zone: String,
    position: [f32; 3],
    area: [f32; 3],
    direction: [f32; 3],
    spread: f32,
    speed: [f32; 2],
    life: [f32; 2],
    gravity: [f32; 3],
    rate: f32,
    size: [[f32; 2]; 2],
    spin: [f32; 2],
    colours: [[f32; 4]; 4],
    times: [f32; 3],
    texture: String,
}

#[derive(ShaderType, Clone, Debug, Default, Reflect)]
struct Params {
    /// direction, half the cone's angle (radians)
    direction: Vec4,
    /// start box, particles per second
    area: Vec4,
    /// speed from, to; life from, to
    motion: Vec4,
    /// gravity, upright column (1) or facing the camera (0)
    gravity: Vec4,
    /// width and height at birth, at death
    size: Vec4,
    /// colour key times, particle count
    times: Vec4,
    /// spin from, to; phase of the emitter
    spin: Vec4,
    colours: [Vec4; 4],
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
struct ParticleMaterial {
    #[uniform(0)]
    params: Params,
    #[texture(1)]
    #[sampler(2)]
    texture: Handle<Image>,
}

impl Material for ParticleMaterial {
    fn vertex_shader() -> ShaderRef {
        shaders::PARTICLES.into()
    }

    fn fragment_shader() -> ShaderRef {
        shaders::PARTICLES.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![
            layout
                .0
                .get_layout(&[Mesh::ATTRIBUTE_POSITION.at_shader_location(0)])?,
        ];
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// The zone an emitter draws with.
#[derive(Component)]
struct JetZone(String);

/// A jet shows with its zone's full detail.
fn follow_zones(
    zones: Query<(&ZoneMesh, &ZoneName, Ref<Visibility>), Without<JetZone>>,
    mut jets: Query<(&JetZone, &mut Visibility)>,
) {
    for (mesh, name, shown) in &zones {
        if mesh.lod || !shown.is_changed() {
            continue;
        }
        for (jet, mut visibility) in &mut jets {
            if jet.0 == name.0 {
                visibility.set_if_neq(*shown);
            }
        }
    }
}

/// `count` quads: xy the corner, z the particle's index.
fn quads(count: u32) -> Mesh {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for i in 0..count {
        for [x, y] in [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]] {
            positions.push([x, y, i as f32]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|c| 4 * i + c));
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices))
}

impl Emitter {
    /// A box around everywhere its particles get, relative to it.
    fn bounds(&self) -> Aabb {
        let life = self.life[1];
        let reach = self.speed[1] * life + 0.5 * Vec3::from(self.gravity).length() * life * life;
        let size = self.size.iter().flatten().fold(0.0_f32, |a, &b| a.max(b));
        let half = Vec3::from(self.area) / 2.0 + Vec3::splat(reach + size);
        Aabb::from_min_max(-half, half)
    }
}

fn spawn(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ParticleMaterial>>,
    assets: Res<AssetServer>,
) {
    let path = paths::assets().join("particles.json");
    let emitters: Vec<Emitter> = match std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(emitters) => emitters,
        Err(e) => {
            error!("reading {}: {e}", path.display());
            return;
        }
    };
    for (i, e) in emitters.iter().enumerate() {
        let count = (e.rate * e.life[1]).ceil().max(1.0) as u32;
        let column = e.spread <= COLUMN;
        let params = Params {
            direction: Vec3::from(e.direction)
                .normalize_or(Vec3::Y)
                .extend(e.spread.to_radians() / 2.0),
            area: Vec3::from(e.area).extend(e.rate),
            motion: Vec4::new(e.speed[0], e.speed[1], e.life[0], e.life[1]),
            gravity: Vec3::from(e.gravity).extend(if column { 1.0 } else { 0.0 }),
            size: Vec4::new(e.size[0][0], e.size[0][1], e.size[1][0], e.size[1][1]),
            times: Vec3::from(e.times).extend(count as f32),
            // golden ratio steps: stacked emitters don't pulse together
            spin: Vec4::new(e.spin[0], e.spin[1], (i as f32 * 0.618_034).fract(), 0.0),
            colours: e.colours.map(Vec4::from),
        };
        commands.spawn((
            Mesh3d(meshes.add(quads(count))),
            MeshMaterial3d(materials.add(ParticleMaterial {
                params,
                texture: assets.load(e.texture.clone()),
            })),
            Transform::from_translation(e.position.into()),
            e.bounds(),
            NoAutoAabb,
            NotShadowCaster,
            JetZone(e.zone.clone()),
            Visibility::default(),
        ));
    }
}
