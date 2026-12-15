//! Loads `assets/world.json` and spawns every world segment's full-detail and
//! LOD scenes, switching between them by distance with Bevy's
//! [`VisibilityRange`] (dithered crossfade).

use std::collections::HashMap;

use bevy::{
    camera::visibility::{RenderLayers, VisibilityRange},
    gltf::{GltfMaterialExtras, GltfMaterialName},
    light::NotShadowCaster,
    math::Affine2,
    prelude::*,
    world_serialization::WorldInstanceReady,
};

use crate::layers::{self, BlendCache, BlendLayered, BlendStandard, LayeredCache, LayeredMaterial};
use serde::Deserialize;

pub fn plugin(app: &mut App) {
    app.insert_resource(load_manifest())
        .init_resource::<LodMode>()
        .init_resource::<DetailDistance>()
        .init_resource::<Unlit>()
        .add_systems(Startup, spawn_zones)
        .add_systems(
            Update,
            (
                (
                    toggle_lod.run_if(crate::menu::controls_active),
                    apply_lod.run_if(
                        resource_changed::<LodMode>.or_else(resource_changed::<DetailDistance>),
                    ),
                )
                    .chain(),
                (
                    toggle_unlit.run_if(crate::menu::controls_active),
                    apply_unlit.run_if(resource_changed::<Unlit>),
                )
                    .chain(),
                animate_water,
            ),
        );
}

/// Water surfaces (the converter names their materials `water_*`): glossy, and
/// their normal map scrolls slowly so the reflections move.
#[derive(Component)]
struct Water;

/// Normal map tiling and drift of water surfaces, in UV units (per second). The
/// converter already scales water UVs to a fixed world size.
const WATER_TILING: f32 = 1.0;
const WATER_DRIFT: Vec2 = Vec2::new(0.012, 0.007);

/// Shows the map unlit (U), to check textures without lighting.
/// `THPG_UNLIT=1` starts in this mode.
#[derive(Resource)]
pub struct Unlit(pub bool);

impl Default for Unlit {
    fn default() -> Self {
        Self(std::env::var("THPG_UNLIT").is_ok_and(|v| v == "1"))
    }
}

/// Full detail is kept within a zone's radius plus this distance from its centre, in metres; LOD shells beyond.
/// Lower is faster: fewer meshes to draw, for the camera and every shadow cascade. The pause menu edits it.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct DetailDistance(pub f32);

impl Default for DetailDistance {
    fn default() -> Self {
        // `THPG_DETAIL` overrides, for benchmarking
        Self(
            std::env::var("THPG_DETAIL")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(100.0),
        )
    }
}
/// Width of the crossfade between full detail and the LOD shell.
const FADE: f32 = 40.0;
/// Beyond the camera's far plane.
const FAR: f32 = 1.0e6;

#[derive(Deserialize, Resource)]
pub struct WorldManifest {
    pub start_zone: String,
    pub zones: HashMap<String, ZoneEntry>,
}

#[derive(Deserialize)]
pub struct ZoneEntry {
    pub spawn: [f32; 3],
    pub glb: String,
    pub lod_glb: Option<String>,
    /// Horizontal half-diagonal of the full-detail bounds. The converter
    /// places every mesh's origin at the zone centre, so `VisibilityRange`
    /// distances are measured from there.
    pub radius: f32,
    pub center: [f32; 3],
    /// The world segment this zone is part of: it shares that segment's
    /// centre and radius, and its LOD shell stands in for this zone too.
    pub lod_parent: Option<String>,
}

/// Render layer of [ShadowProxy] meshes: the sun sees it, cameras don't.
pub const SHADOW_LAYER: usize = 1;

/// Casts the shadow of a blended mesh (its parent) without being drawn.
#[derive(Component)]
pub struct ShadowProxy;

/// Which scenes are shown (L cycles).
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum LodMode {
    /// Full detail near each zone, its LOD shell further away.
    #[default]
    Auto,
    FullDetail,
    Lod,
}

impl LodMode {
    pub fn label(self) -> &'static str {
        match self {
            LodMode::Auto => "auto",
            LodMode::FullDetail => "full detail",
            LodMode::Lod => "LOD",
        }
    }
}

/// Every mesh of a zone's full-detail scene or LOD shell.
#[derive(Component, Clone, Copy)]
pub struct ZoneMesh {
    pub lod: bool,
    /// Whether the zone has a LOD shell to switch to.
    has_lod: bool,
    /// Horizontal half-diagonal of the zone's full-detail bounds.
    radius: f32,
}

impl ZoneMesh {
    fn range(self, mode: LodMode, detail: DetailDistance) -> VisibilityRange {
        // distance from the zone centre at which full detail hands over to the LOD shell
        let switch = self.radius + detail.0;
        let always = VisibilityRange::abrupt(0.0, FAR);
        let never = VisibilityRange::abrupt(0.0, 0.0);
        match mode {
            LodMode::Auto if !self.has_lod => always,
            LodMode::Auto if self.lod => VisibilityRange {
                start_margin: switch..switch + FADE,
                end_margin: FAR..FAR,
                use_aabb: false,
            },
            LodMode::Auto => VisibilityRange {
                start_margin: 0.0..0.0,
                end_margin: switch..switch + FADE,
                use_aabb: false,
            },
            LodMode::FullDetail if self.lod => never,
            LodMode::Lod if !self.lod && self.has_lod => never,
            _ => always,
        }
    }
}
/// On a zone's scene roots: the zone's world.json key.
#[derive(Component)]
pub struct ZoneName(pub String);

/// On a zone's scene roots: the folder of its glTF files, which texture paths are relative to.
#[derive(Component)]
struct ZoneDir(String);

/// The converter's output folder, fixed at build time so the app finds it
/// however it's started.
pub const ASSETS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");
/// Committed, hand-authored data (sounds, tunnel boxes, collision tags), loaded as `data://`.
pub const DATA_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data");

fn load_manifest() -> WorldManifest {
    let path = std::path::Path::new(ASSETS_DIR).join("world.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "reading {}: {e}. Convert the map first: scripts\\convert.ps1 -Game <THPG folder>",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "parsing {}: {e}. Reconvert the map: scripts\\convert.ps1",
            path.display()
        )
    })
}

fn spawn_zones(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    manifest: Res<WorldManifest>,
) {
    for (name, zone) in &manifest.zones {
        let has_lod = zone.lod_glb.is_some() || zone.lod_parent.is_some();
        let scenes =
            std::iter::once((&zone.glb, false)).chain(zone.lod_glb.iter().map(|p| (p, true)));
        for (path, lod) in scenes {
            commands
                .spawn((
                    WorldAssetRoot(
                        asset_server.load(GltfAssetLabel::Scene(0).from_asset(path.clone())),
                    ),
                    ZoneMesh {
                        lod,
                        has_lod,
                        radius: zone.radius,
                    },
                    ZoneName(name.clone()),
                    ZoneDir(path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string()),
                    Transform::default(),
                ))
                .observe(prepare_zone_meshes);
        }
    }
}

/// Runs once per loaded scene. Gives every mesh its LOD range (ranges don't
/// propagate to children), and the game's layered material where the
/// converter wrote a recipe. The converter also stores the game's baked
/// lighting as the glTF occlusion texture for generic viewers; it isn't
/// ambient occlusion, so drop it here.
#[allow(clippy::too_many_arguments)]
fn prepare_zone_meshes(
    ready: On<WorldInstanceReady>,
    mut commands: Commands,
    mode: Res<LodMode>,
    detail: Res<DetailDistance>,
    unlit: Res<Unlit>,
    zones: Query<(&ZoneMesh, &ZoneDir)>,
    children: Query<&Children>,
    mesh_materials: Query<(
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        Option<&GltfMaterialName>,
        Option<&GltfMaterialExtras>,
    )>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered: ResMut<Assets<LayeredMaterial>>,
    mut cache: ResMut<LayeredCache>,
    mut blend: (
        ResMut<BlendCache>,
        ResMut<Assets<BlendLayered>>,
        ResMut<Assets<BlendStandard>>,
    ),
    asset_server: Res<AssetServer>,
) {
    let (blend_cache, blend_layered, blend_standard) =
        (&mut *blend.0, &mut *blend.1, &mut *blend.2);
    let Ok((&zone, dir)) = zones.get(ready.entity) else {
        return;
    };
    for entity in children.iter_descendants(ready.entity) {
        if let Ok((mesh, MeshMaterial3d(material), name, extras)) = mesh_materials.get(entity) {
            commands
                .entity(entity)
                .insert((zone, zone.range(*mode, *detail)));
            if let Some(extras) = extras
                && let Some(handle) = layers::layered(
                    material,
                    name.map_or("", |n| n.0.as_str()),
                    &extras.value,
                    &dir.0,
                    &mut cache,
                    &materials,
                    &mut layered,
                    &asset_server,
                )
            {
                let alpha = layered.get(&handle).map(|m| m.base.alpha_mode);
                let mask = matches!(alpha, Some(AlphaMode::Mask(_)));
                if let Some(mut m) = layered.get_mut(&handle) {
                    m.base.unlit = unlit.0;
                }
                let mut e = commands.entity(entity);
                e.remove::<MeshMaterial3d<StandardMaterial>>();
                if mask {
                    // shadow passes draw the base material, which has no cut-out
                    e.insert(NotShadowCaster);
                }
                if matches!(alpha, Some(AlphaMode::Blend))
                    && let Some(m) = layered.get(&handle)
                {
                    e.insert(MeshMaterial3d(blend_cache.layered(
                        &handle,
                        m,
                        blend_layered,
                    )));
                    shadow_proxy(
                        &mut commands,
                        entity,
                        mesh,
                        MeshMaterial3d(handle),
                        zone.range(*mode, *detail),
                        zone,
                    );
                } else {
                    e.insert(MeshMaterial3d(handle));
                }
                continue;
            }
            let water = name.is_some_and(|n| n.0.starts_with("water_"));
            if water {
                commands.entity(entity).insert(Water);
            }
            if let Some(mut mat) = materials.get_mut(material) {
                mat.occlusion_texture = None;
                mat.unlit = unlit.0;
                // StandardMaterial has no per-pass culling, and its shadows need both faces: plain materials stay
                // two-sided (the layered material culls back faces in the main pass only)
                mat.cull_mode = None;
                mat.double_sided = true;
                if water {
                    mat.reflectance = 0.5;
                    mat.uv_transform = Affine2::from_scale(Vec2::splat(WATER_TILING));
                }
            }
            if let Some(mat) = materials.get(material)
                && matches!(mat.alpha_mode, AlphaMode::Blend)
            {
                let handle = blend_cache.standard(material, mat, blend_standard);
                commands
                    .entity(entity)
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert(MeshMaterial3d(handle));
                shadow_proxy(
                    &mut commands,
                    entity,
                    mesh,
                    MeshMaterial3d(material.clone()),
                    zone.range(*mode, *detail),
                    zone,
                );
            }
        }
    }
}

/// Blend materials can't be bindless (see [BlendCache]), so each is its own bind group, and every shadow cascade
/// would switch between them: at four cascades that cost a third of the frame rate. Instead the blended mesh casts
/// no shadow, and a copy with the original bindless material that only the sun sees ([SHADOW_LAYER]) casts it.
fn shadow_proxy(
    commands: &mut Commands,
    entity: Entity,
    mesh: &Mesh3d,
    material: impl Bundle,
    range: VisibilityRange,
    zone: ZoneMesh,
) {
    commands.entity(entity).insert(NotShadowCaster);
    commands.spawn((
        ShadowProxy,
        mesh.clone(),
        material,
        RenderLayers::layer(SHADOW_LAYER),
        zone,
        range,
        ChildOf(entity),
    ));
}

fn animate_water(
    time: Res<Time>,
    water: Query<
        AnyOf<(
            &MeshMaterial3d<StandardMaterial>,
            &MeshMaterial3d<BlendStandard>,
        )>,
        With<Water>,
    >,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut blended: ResMut<Assets<BlendStandard>>,
) {
    let transform = Affine2::from_scale_angle_translation(
        Vec2::splat(WATER_TILING),
        0.0,
        (WATER_DRIFT * time.elapsed_secs()).fract(),
    );
    let mut seen = std::collections::HashSet::new();
    for (standard, blend) in &water {
        if let Some(MeshMaterial3d(material)) = standard
            && seen.insert(material.id().untyped())
            && let Some(mut mat) = materials.get_mut(material)
        {
            mat.uv_transform = transform;
        }
        if let Some(MeshMaterial3d(material)) = blend
            && seen.insert(material.id().untyped())
            && let Some(mut mat) = blended.get_mut(material)
        {
            mat.base.uv_transform = transform;
        }
    }
}

fn toggle_unlit(keys: Res<ButtonInput<KeyCode>>, mut unlit: ResMut<Unlit>) {
    if keys.just_pressed(KeyCode::KeyU) {
        unlit.0 = !unlit.0;
    }
}

fn apply_unlit(
    unlit: Res<Unlit>,
    meshes: Query<&MeshMaterial3d<StandardMaterial>, With<ZoneMesh>>,
    layered_meshes: Query<&MeshMaterial3d<LayeredMaterial>, With<ZoneMesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered: ResMut<Assets<LayeredMaterial>>,
    mut blend_standard: ResMut<Assets<BlendStandard>>,
    mut blend_layered: ResMut<Assets<BlendLayered>>,
) {
    for MeshMaterial3d(material) in &meshes {
        if let Some(mut mat) = materials.get_mut(material) {
            mat.unlit = unlit.0;
        }
    }
    for MeshMaterial3d(material) in &layered_meshes {
        if let Some(mut mat) = layered.get_mut(material) {
            mat.base.unlit = unlit.0;
        }
    }
    for (_, mat) in blend_standard.iter_mut() {
        mat.base.unlit = unlit.0;
    }
    for (_, mat) in blend_layered.iter_mut() {
        mat.base.base.unlit = unlit.0;
    }
}

/// How many world segments show full detail and how many their LOD shell, from `eye`. A segment crossfading
/// between the two counts as both.
pub fn detail_counts(
    manifest: &WorldManifest,
    mode: LodMode,
    detail: DetailDistance,
    eye: Vec3,
) -> (usize, usize) {
    let (mut full, mut lod) = (0, 0);
    for zone in manifest.zones.values().filter(|z| z.lod_parent.is_none()) {
        let (f, l) = match mode {
            LodMode::FullDetail => (true, false),
            LodMode::Lod => (zone.lod_glb.is_none(), zone.lod_glb.is_some()),
            LodMode::Auto if zone.lod_glb.is_none() => (true, false),
            LodMode::Auto => {
                let switch = zone.radius + detail.0;
                let d = eye.distance(Vec3::from(zone.center));
                (d < switch + FADE, d > switch)
            }
        };
        full += f as usize;
        lod += l as usize;
    }
    (full, lod)
}

fn toggle_lod(keys: Res<ButtonInput<KeyCode>>, mut mode: ResMut<LodMode>) {
    if keys.just_pressed(KeyCode::KeyL) {
        *mode = match *mode {
            LodMode::Auto => LodMode::FullDetail,
            LodMode::FullDetail => LodMode::Lod,
            LodMode::Lod => LodMode::Auto,
        };
    }
}

fn apply_lod(
    mode: Res<LodMode>,
    detail: Res<DetailDistance>,
    mut meshes: Query<(&ZoneMesh, &mut VisibilityRange)>,
) {
    for (zone, mut range) in &mut meshes {
        *range = zone.range(*mode, *detail);
    }
}

/// Where the camera starts: the start zone's restart point.
pub fn spawn_point(manifest: &WorldManifest) -> Vec3 {
    manifest
        .zones
        .get(&manifest.start_zone)
        .map_or(Vec3::ZERO, |z| Vec3::from(z.spawn))
}
