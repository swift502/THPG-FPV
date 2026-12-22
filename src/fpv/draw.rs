//! libfpv's Dear ImGui draw data (the F8 overlay, the Betaflight OSD) as 2D meshes on an overlay
//! camera drawn over everything. Draw commands are clipped to their rectangles on the CPU, so each
//! layer is one mesh. The overlay camera only runs when a layer is visible.

use std::sync::OnceLock;

use bevy::{
    asset::RenderAssetUsages,
    camera::{
        CameraOutputMode,
        visibility::{NoFrustumCulling, RenderLayers},
    },
    core_pipeline::tonemapping::Tonemapping,
    ecs::system::SystemParam,
    mesh::PrimitiveTopology,
    prelude::*,
    render::render_resource::{BlendState, Extent3d, TextureDimension, TextureFormat},
    sprite_render::AlphaMode2d,
    window::PrimaryWindow,
};

use super::{Api, DrawData, TEXTURE_OSD_FONT, TEXTURE_OVERLAY_FONT, api, texture};

const OVERLAY_LAYER: usize = 1;

/// A mesh of libfpv draw data on the overlay camera, textured with one of its textures.
#[derive(Component)]
pub struct DrawLayer {
    texture_id: u64,
    mesh: Handle<Mesh>,
    material: Handle<ColorMaterial>,
    /// The texture's revision in `material`.
    revision: Option<u32>,
}

/// The F8 overlay's layer.
#[derive(Component)]
pub(super) struct OverlayLayer;

/// The Betaflight OSD's layer, under the overlay; drawn by `video.rs`.
#[derive(Component)]
pub struct OsdLayer;

/// The overlay camera, over the 3D camera, its UI and its post effects, and the two layers.
pub(super) fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    // its own transparent image is blended in, premultiplied: the overlay draws onto a cleared
    // transparent target
    commands.spawn((
        Camera2d,
        Camera {
            order: 1,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            ..default()
        },
        Msaa::Off,
        Tonemapping::None,
        RenderLayers::layer(OVERLAY_LAYER),
    ));
    let mut layer = |texture_id: u64, z: f32| {
        // a placeholder triangle until there is something to draw
        let mesh = meshes.add(layer_mesh(
            vec![[0.0; 3]; 3],
            vec![[0.0; 2]; 3],
            vec![[0.0; 4]; 3],
        ));
        let material = materials.add(ColorMaterial {
            alpha_mode: AlphaMode2d::Blend,
            ..default()
        });
        (
            DrawLayer {
                texture_id,
                mesh: mesh.clone(),
                material: material.clone(),
                revision: None,
            },
            Mesh2d(mesh),
            MeshMaterial2d(material),
            RenderLayers::layer(OVERLAY_LAYER),
            NoFrustumCulling,
            Visibility::Hidden,
            Transform::from_xyz(0.0, 0.0, z),
        )
    };
    let osd = layer(TEXTURE_OSD_FONT, -1.0);
    commands.spawn((OsdLayer, osd));
    let overlay = layer(TEXTURE_OVERLAY_FONT, 0.0);
    commands.spawn((OverlayLayer, overlay));
}

/// Builds this frame's overlay.
pub(super) fn draw_overlay(
    time: Res<Time<Real>>,
    mut assets: DrawAssets,
    window: Single<&Window, With<PrimaryWindow>>,
    layer: Single<(&mut DrawLayer, &mut Visibility), With<OverlayLayer>>,
) {
    let Some(api) = api() else { return };
    let (mut layer, mut visibility) = layer.into_inner();
    // SAFETY: the draw data stays valid until the next call
    let data = unsafe { (api.overlay_render)(time.delta_secs()).as_ref() };
    assets.draw(api, data, window.size(), &mut layer, &mut visibility);
}

/// Avoid clearing and compositing a transparent window-sized image when both layers are empty.
pub(super) fn overlay_camera(
    mut camera: Single<&mut Camera, With<Camera2d>>,
    layers: Query<&Visibility, With<DrawLayer>>,
) {
    let active = layers.iter().any(|v| *v != Visibility::Hidden);
    if camera.is_active != active {
        camera.is_active = active;
    }
}

/// What drawing a [`DrawLayer`] changes.
#[derive(SystemParam)]
pub struct DrawAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<ColorMaterial>>,
}

impl DrawAssets<'_> {
    /// Turns libfpv draw data into the layer's mesh, or hides it when there is nothing to draw.
    /// `window` is the window's size in points, which the draw data's positions are in.
    pub fn draw(
        &mut self,
        api: &Api,
        data: Option<&DrawData>,
        window: Vec2,
        layer: &mut DrawLayer,
        visibility: &mut Visibility,
    ) {
        let mut show = |shown: bool| {
            let wanted = if shown {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            // compared first: a write marks it changed
            if *visibility != wanted {
                *visibility = wanted;
            }
        };
        let Some(data) = data.filter(|d| d.total_index_count > 0) else {
            show(false);
            return;
        };
        self.update_texture(api, layer);
        let mesh = layer_mesh_from(data, layer.texture_id, window);
        show(mesh.is_some());
        if let Some(mesh) = mesh {
            let _ = self.meshes.insert(&layer.mesh, mesh);
        }
    }

    /// Gives the layer's material libfpv's texture when its revision has changed.
    fn update_texture(&mut self, api: &Api, layer: &mut DrawLayer) {
        let Some(texture) = texture(api, layer.texture_id) else {
            return;
        };
        if layer.revision == Some(texture.revision) {
            return;
        }
        layer.revision = Some(texture.revision);
        let image = Image::new(
            Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            texture.rgba.to_vec(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        // a new image, not replaced in place: Bevy's material keeps (and mixes up) replaced ones
        let image = self.images.add(image);
        if let Some(mut material) = self.materials.get_mut(&layer.material) {
            material.texture = Some(image);
        }
    }
}

fn layer_mesh(positions: Vec<[f32; 3]>, uvs: Vec<[f32; 2]>, colors: Vec<[f32; 4]>) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

/// The triangles of `data` drawn with `texture_id`, clipped, as a mesh in the 2D camera's units;
/// `None` when there are none.
fn layer_mesh_from(data: &DrawData, texture_id: u64, window: Vec2) -> Option<Mesh> {
    // window points, top-left origin, to the 2D camera's units: centred, y up
    let half = window * 0.5;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let mut push = |v: ClipVertex| {
        positions.push([v.pos.x - half.x, half.y - v.pos.y, 0.0]);
        uvs.push(v.uv.to_array());
        colors.push(v.color.to_array());
    };
    let mut polygon = Vec::with_capacity(8);
    let mut scratch = Vec::with_capacity(8);

    // SAFETY: counts and pointers come from libfpv and describe its own buffers
    let lists = unsafe { std::slice::from_raw_parts(data.lists, data.list_count as usize) };
    for list in lists {
        let (vertices, indices, commands) = unsafe {
            (
                std::slice::from_raw_parts(list.vertices, list.vertex_count as usize),
                std::slice::from_raw_parts(list.indices, list.index_count as usize),
                std::slice::from_raw_parts(list.commands, list.command_count as usize),
            )
        };
        for command in commands {
            if command.texture_id != texture_id {
                continue;
            }
            let [x1, y1, x2, y2] = command.clip_rect;
            let (min, max) = (Vec2::new(x1, y1), Vec2::new(x2, y2));
            if min.x >= max.x || min.y >= max.y {
                continue;
            }
            let start = command.index_offset as usize;
            let end = (start + command.index_count as usize).min(indices.len());
            for &triangle in indices[start..end].as_chunks().0 {
                let vertex = |i: u32| {
                    let v = vertices[(i + command.vertex_offset) as usize];
                    ClipVertex {
                        pos: Vec2::from(v.pos),
                        uv: Vec2::from(v.uv),
                        color: linear_color(v.color),
                    }
                };
                let [a, b, c] = triangle.map(vertex);
                let inside = |v: &ClipVertex| v.pos.cmpge(min).all() && v.pos.cmple(max).all();
                if inside(&a) && inside(&b) && inside(&c) {
                    push(a);
                    push(b);
                    push(c);
                    continue;
                }
                let lo = a.pos.min(b.pos).min(c.pos);
                let hi = a.pos.max(b.pos).max(c.pos);
                if lo.cmpge(max).any() || hi.cmple(min).any() {
                    continue;
                }
                polygon.clear();
                polygon.extend([a, b, c]);
                clip_polygon(&mut polygon, &mut scratch, min, max);
                for i in 1..polygon.len().saturating_sub(1) {
                    push(polygon[0]);
                    push(polygon[i]);
                    push(polygon[i + 1]);
                }
            }
        }
    }
    (!positions.is_empty()).then(|| layer_mesh(positions, uvs, colors))
}

/// A draw vertex colour (sRGB, packed RGBA) in linear RGB with straight alpha.
fn linear_color(c: u32) -> Vec4 {
    static SRGB_TO_LINEAR: OnceLock<[f32; 256]> = OnceLock::new();
    let table = SRGB_TO_LINEAR
        .get_or_init(|| std::array::from_fn(|v| Color::srgb_u8(v as u8, 0, 0).to_linear().red));
    let channel = |shift: u32| ((c >> shift) & 0xff) as usize;
    Vec4::new(
        table[channel(0)],
        table[channel(8)],
        table[channel(16)],
        channel(24) as f32 / 255.0,
    )
}

/// A draw vertex during clipping: window points, top-left origin; linear colour.
#[derive(Clone, Copy)]
struct ClipVertex {
    pos: Vec2,
    uv: Vec2,
    color: Vec4,
}

impl ClipVertex {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            pos: self.pos.lerp(other.pos, t),
            uv: self.uv.lerp(other.uv, t),
            color: self.color.lerp(other.color, t),
        }
    }
}

/// Sutherland-Hodgman against an axis-aligned rectangle.
fn clip_polygon(
    polygon: &mut Vec<ClipVertex>,
    scratch: &mut Vec<ClipVertex>,
    min: Vec2,
    max: Vec2,
) {
    // each edge: the distance inside it
    let edges: [&dyn Fn(Vec2) -> f32; 4] =
        [&|p| p.x - min.x, &|p| max.x - p.x, &|p| p.y - min.y, &|p| {
            max.y - p.y
        }];
    for inside in edges {
        scratch.clear();
        for i in 0..polygon.len() {
            let a = polygon[i];
            let b = polygon[(i + 1) % polygon.len()];
            let (da, db) = (inside(a.pos), inside(b.pos));
            if da >= 0.0 {
                scratch.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                scratch.push(a.lerp(b, da / (da - db)));
            }
        }
        std::mem::swap(polygon, scratch);
        if polygon.is_empty() {
            return;
        }
    }
}
