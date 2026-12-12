//! Loads `assets/world.json` and spawns every zone's full-detail and LOD scenes.

use std::collections::HashMap;

use bevy::{prelude::*, world_serialization::WorldInstanceReady};
use serde::Deserialize;

pub fn plugin(app: &mut App) {
    app.insert_resource(load_manifest())
        .init_resource::<ShowLod>()
        .add_systems(Startup, spawn_zones)
        .add_systems(Update, (toggle_lod, apply_lod.run_if(resource_changed::<ShowLod>)).chain());
}

#[derive(Deserialize, Resource)]
pub struct WorldManifest {
    pub zones: HashMap<String, ZoneEntry>,
}

#[derive(Deserialize)]
pub struct ZoneEntry {
    pub spawn: [f32; 3],
    pub glb: String,
    pub lod_glb: Option<String>,
}

/// Shows the zones' distant LOD shells instead of the full-detail scenes (L).
#[derive(Resource, Default)]
pub struct ShowLod(pub bool);

/// Root of a zone's full-detail scene or its LOD scene.
#[derive(Component)]
struct ZoneRoot {
    lod: bool,
}

/// The converter's output folder, fixed at build time so the app finds it
/// however it's started.
pub const ASSETS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

fn load_manifest() -> WorldManifest {
    let path = std::path::Path::new(ASSETS_DIR).join("world.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("reading {}: {e}. Convert the map first: scripts\\convert.ps1 -Game <THPG folder>", path.display())
    });
    serde_json::from_str(&text).expect("parsing world.json")
}

fn spawn_zones(mut commands: Commands, asset_server: Res<AssetServer>, manifest: Res<WorldManifest>, show_lod: Res<ShowLod>) {
    for zone in manifest.zones.values() {
        let scenes = std::iter::once((&zone.glb, false)).chain(zone.lod_glb.iter().map(|p| (p, true)));
        for (path, lod) in scenes {
            commands
                .spawn((
                    WorldAssetRoot(asset_server.load(GltfAssetLabel::Scene(0).from_asset(path.clone()))),
                    ZoneRoot { lod },
                    Transform::default(),
                    lod_visibility(lod, show_lod.0),
                ))
                .observe(prepare_zone_meshes);
        }
    }
}

fn lod_visibility(lod: bool, show_lod: bool) -> Visibility {
    if lod == show_lod { Visibility::Inherited } else { Visibility::Hidden }
}

/// Runs once per loaded scene. The converter stores the game's baked lighting
/// as the glTF occlusion texture for generic viewers; it isn't ambient
/// occlusion, so drop it here.
fn prepare_zone_meshes(
    ready: On<WorldInstanceReady>,
    children: Query<&Children>,
    mesh_materials: Query<&MeshMaterial3d<StandardMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for entity in children.iter_descendants(ready.entity) {
        if let Ok(MeshMaterial3d(material)) = mesh_materials.get(entity)
            && let Some(mut mat) = materials.get_mut(material)
        {
            mat.occlusion_texture = None;
        }
    }
}

fn toggle_lod(keys: Res<ButtonInput<KeyCode>>, mut show_lod: ResMut<ShowLod>) {
    if keys.just_pressed(KeyCode::KeyL) {
        show_lod.0 = !show_lod.0;
    }
}

fn apply_lod(show_lod: Res<ShowLod>, mut zones: Query<(&ZoneRoot, &mut Visibility)>) {
    for (zone, mut visibility) in &mut zones {
        *visibility = lod_visibility(zone.lod, show_lod.0);
    }
}

/// Where the camera starts: the first zone's restart point.
pub fn spawn_point(manifest: &WorldManifest) -> Vec3 {
    manifest.zones.values().next().map_or(Vec3::ZERO, |z| Vec3::from(z.spawn))
}
