//! Mean linear texture colour and tint for each mesh. Read the original
//! material even while inspection displays a solid debug colour.

use bevy::{
    asset::LoadState, ecs::system::SystemParam, platform::collections::HashMap, prelude::*,
    render::render_resource::TextureFormat,
};

use crate::{
    render::layers::{BlendLayered, BlendStandard, LayeredMaterial},
    world::MapSurface,
};

/// Albedo of meshes without a readable material or texture.
const FALLBACK: f32 = 0.4;
/// Brightest albedo: nothing reflects all light.
const MAX: f32 = 0.9;

/// Mean colours of the textures already read (`None`: unreadable).
pub(super) type TextureCache = HashMap<AssetId<Image>, Option<Vec3>>;

#[derive(SystemParam)]
pub(super) struct Materials<'w, 's> {
    server: Res<'w, AssetServer>,
    query: Query<
        'w,
        's,
        (
            &'static MapSurface,
            Option<&'static bevy::gltf::GltfMaterialName>,
        ),
    >,
    standard: Res<'w, Assets<StandardMaterial>>,
    layered: Res<'w, Assets<LayeredMaterial>>,
    blend_layered: Res<'w, Assets<BlendLayered>>,
    blend_standard: Res<'w, Assets<BlendStandard>>,
}

impl Materials<'_, '_> {
    /// Tunnel shells have no material key, but still participate in the bake.
    pub fn name(&self, entity: Entity) -> Option<&str> {
        let (_, name) = self.query.get(entity).ok()?;
        Some(name.map_or("", |n| n.0.as_str()))
    }

    /// Return the original PBR base, tagged emission colour and reflectance.
    pub fn surface(
        &self,
        images: &Assets<Image>,
        entity: Entity,
        cache: &mut TextureCache,
        tagged: bool,
    ) -> Option<(&StandardMaterial, Vec3, Vec3)> {
        let (&surface, _) = self.query.get(entity).ok()?;
        let (base, layers) = match surface {
            MapSurface::Standard(id) => (self.standard.get(id)?, None),
            MapSurface::BlendStandard(id) => (&self.blend_standard.get(id)?.base, None),
            MapSurface::Layered(id) => {
                let m = self.layered.get(id)?;
                (&m.base, Some(&m.extension))
            }
            MapSurface::BlendLayered(id) => {
                let m = &self.blend_layered.get(id)?.base;
                (&m.base, Some(&m.extension))
            }
        };
        let texture = layers
            .and_then(|l| l.albedo_texture())
            .or(base.base_color_texture.as_ref());
        let base_tint = Vec3::from_array(base.base_color.to_linear().to_f32_array_no_alpha());
        let mut mean = |texture: Option<&Handle<Image>>| -> Option<Vec3> {
            let Some(t) = texture else {
                return Some(Vec3::ONE);
            };
            if !images.contains(t.id())
                && matches!(
                    self.server.get_load_state(t),
                    Some(LoadState::NotLoaded | LoadState::Loading)
                )
            {
                return None;
            }
            Some(
                cache
                    .entry(t.id())
                    .or_insert_with(|| images.get(t).and_then(image_average))
                    .unwrap_or(Vec3::splat(FALLBACK)),
            )
        };
        let colour = base_tint * mean(texture)?;
        let emission = if tagged {
            colour * layers.map_or(Vec3::ONE, |l| l.albedo_tint())
        } else {
            // Native emissive materials can supply a separate colour map.
            Vec3::from_array(base.emissive.to_f32_array_no_alpha())
                * mean(base.emissive_texture.as_ref())?
        };
        let albedo = if texture.is_none() {
            base_tint * FALLBACK
        } else {
            colour
        };
        Some((base, emission, albedo.min(Vec3::splat(MAX))))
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
