//! Share identical GPU samplers. Bevy counts each distinct sampler towards the
//! bindless material group's limit, even if it has exactly the same filtering.

use std::collections::HashMap;

use bevy::{
    image::{ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::{
        GpuResourceAppExt, Render, RenderApp, RenderSystems,
        erased_render_asset::prepare_erased_assets,
        render_asset::{ExtractedAssets, RenderAssets, prepare_assets},
        render_resource::Sampler,
        texture::GpuImage,
    },
};

use super::layers::LayeredMaterial;

pub fn plugin(app: &mut App) {
    app.sub_app_mut(RenderApp)
        .init_gpu_resource::<Samplers>()
        .add_systems(
            Render,
            (
                collect.before(prepare_assets::<GpuImage>),
                apply
                    .after(prepare_assets::<GpuImage>)
                    .before(prepare_erased_assets::<MeshMaterial3d<StandardMaterial>>)
                    .before(prepare_erased_assets::<MeshMaterial3d<LayeredMaterial>>),
            )
                .in_set(RenderSystems::PrepareAssets),
        );
}

#[derive(Resource, Default)]
struct Samplers {
    shared: Vec<(ImageSamplerDescriptor, Option<Sampler>)>,
    pending: HashMap<AssetId<Image>, usize>,
}

fn collect(images: Res<ExtractedAssets<GpuImage>>, mut samplers: ResMut<Samplers>) {
    for id in &images.removed {
        samplers.pending.remove(id);
    }
    for (id, image) in &images.extracted {
        samplers.pending.remove(id);
        if image.texture_descriptor.mip_level_count <= 1 {
            continue;
        }
        let ImageSampler::Descriptor(desc) = &image.sampler else {
            continue;
        };
        let index = samplers
            .shared
            .iter()
            .position(|(d, _)| d == desc)
            .unwrap_or_else(|| {
                let i = samplers.shared.len();
                samplers.shared.push((desc.clone(), None));
                i
            });
        samplers.pending.insert(*id, index);
    }
}

fn apply(mut images: ResMut<RenderAssets<GpuImage>>, samplers: ResMut<Samplers>) {
    let Samplers { shared, pending } = samplers.into_inner();
    if pending.is_empty() {
        return;
    }
    // An upload may be deferred by Bevy's per-frame asset budget.
    pending.retain(|id, index| {
        let Some(image) = images.get_mut(*id) else {
            return true;
        };
        let sampler = shared[*index]
            .1
            .get_or_insert_with(|| image.sampler.clone());
        image.sampler = sampler.clone();
        false
    });
}
