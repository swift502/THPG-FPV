//! Surface colours for the bake: one albedo per mesh, its material's tint times its colour texture's mean.

use bevy::{
    asset::LoadState, ecs::system::SystemParam, platform::collections::HashMap, prelude::*,
    render::render_resource::TextureFormat,
};

use crate::render::layers::{BlendLayered, BlendStandard, LayeredMaterial};

/// Albedo of meshes without a readable material or texture.
const FALLBACK: f32 = 0.4;
/// Brightest albedo: nothing reflects all light.
const MAX: f32 = 0.9;

/// Mean colours of the textures already read (`None`: unreadable).
pub(super) type TextureCache = HashMap<AssetId<Image>, Option<Vec3>>;

/// A mesh's material, of whichever type it has.
type MeshMaterials = (
    Option<&'static MeshMaterial3d<StandardMaterial>>,
    Option<&'static MeshMaterial3d<LayeredMaterial>>,
    Option<&'static MeshMaterial3d<BlendLayered>>,
    Option<&'static MeshMaterial3d<BlendStandard>>,
);

#[derive(SystemParam)]
pub(super) struct Materials<'w, 's> {
    server: Res<'w, AssetServer>,
    query: Query<'w, 's, MeshMaterials>,
    standard: Res<'w, Assets<StandardMaterial>>,
    layered: Res<'w, Assets<LayeredMaterial>>,
    blend_layered: Res<'w, Assets<BlendLayered>>,
    blend_standard: Res<'w, Assets<BlendStandard>>,
}

impl Materials<'_, '_> {
    /// Wait for textures still loading. Never cache a temporary fallback for the whole bake.
    pub fn albedo(
        &self,
        images: &Assets<Image>,
        entity: Entity,
        cache: &mut TextureCache,
    ) -> Option<Vec3> {
        let Some((base, texture)) = self.material(entity) else {
            return Some(Vec3::splat(FALLBACK));
        };
        let tint = Vec3::from_slice(&base.base_color.to_linear().to_f32_array_no_alpha());
        if let Some(t) = texture
            && !images.contains(t.id())
            && matches!(
                self.server.get_load_state(t),
                Some(LoadState::NotLoaded | LoadState::Loading)
            )
        {
            return None;
        }
        let texture = texture.and_then(|t| {
            *cache
                .entry(t.id())
                .or_insert_with(|| images.get(t).and_then(image_average))
        });
        Some((tint * texture.unwrap_or(Vec3::splat(FALLBACK))).min(Vec3::splat(MAX)))
    }

    /// The mesh's base material and the texture carrying its colour.
    fn material(&self, entity: Entity) -> Option<(&StandardMaterial, Option<&Handle<Image>>)> {
        let (standard, layered, blend_layered, blend_standard) = self.query.get(entity).ok()?;
        let layered = layered.and_then(|m| self.layered.get(&m.0)).or_else(|| {
            blend_layered
                .and_then(|m| self.blend_layered.get(&m.0))
                .map(|m| &m.base)
        });
        if let Some(m) = layered {
            let texture = m.extension.albedo_texture();
            return Some((&m.base, texture.or(m.base.base_color_texture.as_ref())));
        }
        let m = standard.and_then(|m| self.standard.get(&m.0)).or_else(|| {
            blend_standard
                .and_then(|m| self.blend_standard.get(&m.0))
                .map(|m| &m.base)
        })?;
        Some((m, m.base_color_texture.as_ref()))
    }
}

/// Mean linear colour of an 8-bit RGBA image, from about 4096 of its pixels.
fn image_average(image: &Image) -> Option<Vec3> {
    let data = image.data.as_ref()?;
    let srgb = match image.texture_descriptor.format {
        TextureFormat::Rgba8UnormSrgb => true,
        TextureFormat::Rgba8Unorm => false,
        _ => return None,
    };
    // level 0 only; the mip levels follow it
    let size = image.texture_descriptor.size;
    let pixels = (data.len() / 4).min((size.width * size.height) as usize);
    if pixels == 0 {
        return None;
    }
    let step = (pixels / 4096).max(1);
    let mut sum = Vec3::ZERO;
    let mut n = 0.0;
    for px in data[..pixels * 4].as_chunks::<4>().0.iter().step_by(step) {
        let c = if srgb {
            Color::srgb_u8(px[0], px[1], px[2]).to_linear()
        } else {
            LinearRgba::rgb(
                px[0] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[2] as f32 / 255.0,
            )
        };
        sum += Vec3::new(c.red, c.green, c.blue);
        n += 1.0;
    }
    Some(sum / n)
}
