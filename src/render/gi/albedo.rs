//! The bake's view of a material: one albedo and one emitted colour per mesh, from its tints and its textures' mean
//! colours.

use bevy::{
    asset::LoadState, platform::collections::HashMap, prelude::*,
    render::render_resource::TextureFormat,
};

use crate::render::layers::Layers;

/// Albedo of meshes without a readable material or texture.
const FALLBACK: f32 = 0.4;
/// Brightest albedo: nothing reflects all light.
const MAX: f32 = 0.9;

/// Mean colours of the textures read so far (`None`: unreadable).
#[derive(Default)]
pub(super) struct TextureMeans(HashMap<AssetId<Image>, Option<Vec3>>);

impl TextureMeans {
    /// A texture's mean linear colour, white without one. `None` while it loads.
    pub fn mean(
        &mut self,
        texture: Option<&Handle<Image>>,
        images: &Assets<Image>,
        server: &AssetServer,
    ) -> Option<Vec3> {
        let Some(texture) = texture else {
            return Some(Vec3::ONE);
        };
        if !images.contains(texture)
            && matches!(
                server.get_load_state(texture),
                Some(LoadState::NotLoaded | LoadState::Loading)
            )
        {
            return None;
        }
        let mean = self
            .0
            .entry(texture.id())
            .or_insert_with(|| images.get(texture).and_then(image_average));
        Some(mean.unwrap_or(Vec3::splat(FALLBACK)))
    }
}

fn texture<'a>(
    base: &'a StandardMaterial,
    layers: Option<&'a Layers>,
) -> Option<&'a Handle<Image>> {
    layers
        .and_then(Layers::albedo_texture)
        .or(base.base_color_texture.as_ref())
}

fn rgb(colour: LinearRgba) -> Vec3 {
    Vec3::from_array(colour.to_f32_array_no_alpha())
}

/// The base texture's mean colour, tinted.
pub(super) fn base_colour(
    base: &StandardMaterial,
    layers: Option<&Layers>,
    mean: &mut impl FnMut(Option<&Handle<Image>>) -> Option<Vec3>,
) -> Option<Vec3> {
    Some(rgb(base.base_color.to_linear()) * mean(texture(base, layers))?)
}

/// What a surface with this [`base_colour`] reflects.
pub(super) fn albedo(colour: Vec3, base: &StandardMaterial, layers: Option<&Layers>) -> Vec3 {
    let colour = if texture(base, layers).is_none() {
        colour * FALLBACK
    } else {
        colour
    };
    colour.min(Vec3::splat(MAX))
}

/// The light of a material tagged emissive: its own colour (see `emission`).
pub(super) fn tagged_emission(colour: Vec3, layers: Option<&Layers>) -> Vec3 {
    colour * layers.map_or(Vec3::ONE, Layers::albedo_tint)
}

/// The light a material emits untagged.
pub(super) fn native_emission(
    base: &StandardMaterial,
    mean: &mut impl FnMut(Option<&Handle<Image>>) -> Option<Vec3>,
) -> Option<Vec3> {
    Some(rgb(base.emissive) * mean(base.emissive_texture.as_ref())?)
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
