//! Water jets: `data/world/water_jets.json`, edited by hand and read at start, drawn by `particles.wesl`.
//!
//! A jet is a stack of particle emitters, its kind's layers. One mesh per emitter, a quad per particle it can have alive. The vertex shader works each particle's state out
//! from the time, so nothing is updated on the CPU. Columns (hardly any spread) are upright cards turned to the
//! camera, the rest face it. Lit by the sun and its shadows; they cast none and are not in the lightmap or collision.

use std::collections::HashMap;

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
    data_file, shaders,
    world::{ZoneMesh, ZoneName},
};

/// Spread (degrees) up to which an emitter is a column.
const COLUMN: f32 = 5.0;
/// When a particle reaches its second, third and last colour, as shares of its life.
const COLOUR_TIMES: Vec3 = Vec3::new(0.184, 0.77, 1.0);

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

/// `water_jets.json`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaterJets {
    /// What the jets are made of, by name.
    kinds: HashMap<String, Vec<Emitter>>,
    jets: Vec<Jet>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Jet {
    /// The zone it draws with.
    zone: String,
    kind: String,
    position: [f32; 3],
}

/// One layer of a jet, shooting straight up.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Emitter {
    texture: Texture,
    /// Metres above the jet's position.
    height: f32,
    /// Particles per second.
    rate: f32,
    /// Seconds and metres per second: particles pick between the two.
    life: [f32; 2],
    speed: [f32; 2],
    /// Full angle of the cone the particles leave in, degrees.
    spread: f32,
    /// Metres per second squared, downwards.
    gravity: f32,
    /// Size of the box particles start in.
    area: [f32; 3],
    /// Width and height in metres, at birth and at death.
    size: [[f32; 2]; 2],
    /// Radians per second, either way at most.
    spin: f32,
    /// Linear RGB and alpha at birth and at [`COLOUR_TIMES`].
    colours: [[f32; 4]; 4],
}

/// The game's particle images, written by the converter.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Texture {
    Spray,
    Drops,
}

impl Texture {
    fn path(self) -> &'static str {
        match self {
            Self::Spray => "particles/b093b8ca.ktx2",
            Self::Drops => "particles/798f1135.ktx2",
        }
    }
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

/// The zone a jet draws with.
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
        let reach = self.speed[1] * life + 0.5 * self.gravity.abs() * life * life;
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
    let WaterJets { kinds, jets } = data_file!("world/water_jets.json").load();
    let emitters = jets.iter().flat_map(|jet| {
        let layers = kinds.get(&jet.kind).unwrap_or_else(|| {
            error!("water_jets.json: no kind {:?}", jet.kind);
            const { &Vec::new() }
        });
        layers.iter().map(move |e| (jet, e))
    });
    for (i, (jet, e)) in emitters.enumerate() {
        let count = (e.rate * e.life[1]).ceil().max(1.0) as u32;
        let column = e.spread <= COLUMN;
        let params = Params {
            direction: Vec3::Y.extend(e.spread.to_radians() / 2.0),
            area: Vec3::from(e.area).extend(e.rate),
            motion: Vec4::new(e.speed[0], e.speed[1], e.life[0], e.life[1]),
            gravity: (Vec3::NEG_Y * e.gravity).extend(if column { 1.0 } else { 0.0 }),
            size: Vec4::new(e.size[0][0], e.size[0][1], e.size[1][0], e.size[1][1]),
            times: COLOUR_TIMES.extend(count as f32),
            // golden ratio steps: stacked emitters don't pulse together
            spin: Vec4::new(-e.spin, e.spin, (i as f32 * 0.618_034).fract(), 0.0),
            colours: e.colours.map(Vec4::from),
        };
        commands.spawn((
            Mesh3d(meshes.add(quads(count))),
            MeshMaterial3d(materials.add(ParticleMaterial {
                params,
                texture: assets.load(e.texture.path()),
            })),
            Transform::from_translation(Vec3::from(jet.position) + Vec3::Y * e.height),
            e.bounds(),
            NoAutoAabb,
            NotShadowCaster,
            JetZone(jet.zone.clone()),
            Visibility::default(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_jet_has_its_kind() {
        let file = data_file!("world/water_jets.json");
        let WaterJets { kinds, jets } = serde_json::from_slice(file.built_in).unwrap();
        for jet in &jets {
            assert!(kinds.contains_key(&jet.kind), "no kind {:?}", jet.kind);
        }
    }
}
