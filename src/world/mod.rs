//! Loads `assets/world.json` (in `paths::assets`) and spawns every world segment's full-detail and LOD scenes; which of
//! them show is [`crate::world::zones`]' choice. `surfaces` gives their meshes the final materials as they load.
//! Embedded occluders block sunlight and GI. [`SceneMeshes`] lists a scene's placed meshes for the geometry built from
//! them: collision and the GI bake. Also objects that spin ([`SPINNING`]), the areas' ambient loops (`ambience`), water
//! sounds (`water_sounds`), what stands still in the breeze (`wind`) and which meshes cast shadows (`casters`).

pub mod ambience;
pub mod casters;
pub mod lights;
pub mod portals;
pub mod spawns;
mod surfaces;
pub mod tags;
pub mod water_sounds;
pub mod wind;
pub mod zones;

use std::collections::HashMap;

use bevy::{
    camera::visibility::RenderLayers,
    ecs::system::SystemParam,
    gltf::{DefaultGltfImageSampler, GltfMaterialName},
    math::Affine3A,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use serde::Deserialize;

use crate::paths::Data;

pub use surfaces::{Anisotropy, MapMaterials, MapSurface, Unlit, sampler};

pub fn plugin(app: &mut App) {
    app.insert_resource(load_manifest())
        .insert_resource(lights::Lights::load())
        .insert_resource(spawns::Spawns::load())
        .add_plugins((
            surfaces::plugin,
            portals::plugin,
            tags::plugin,
            zones::plugin,
            ambience::plugin,
            water_sounds::plugin,
            wind::plugin,
            casters::plugin,
        ))
        .add_systems(Startup, spawn_zones.after(crate::ui::menu::load_settings))
        .add_systems(Update, spin);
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
            root.observe(surfaces::prepare_zone_meshes);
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
