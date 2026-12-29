//! Material tags: lists of material keys in `data/tags/` (see `paths`), one [`Tagged`] resource per [`Tag`]. Tagging
//! mode (`inspect::tagging`, dev builds) edits them, except puddles, which are edited by hand.

use std::{collections::BTreeSet, marker::PhantomData};

use bevy::prelude::*;

use crate::{data_file, paths::DataFile};

pub fn plugin(app: &mut App) {
    app.insert_resource(Tagged::<NoCollision>::load())
        .insert_resource(Tagged::<Wire>::load())
        .insert_resource(Tagged::<Emissive>::load())
        .insert_resource(Tagged::<LowEmissive>::load())
        .insert_resource(Tagged::<NoGiOcclusion>::load())
        .insert_resource(Tagged::<NoSway>::load())
        .insert_resource(Tagged::<NoShadow>::load())
        .insert_resource(Tagged::<Puddles>::load());
}

/// What a list of materials means, and its data file.
pub trait Tag: Send + Sync + 'static {
    /// As inspection shows it.
    const NAME: &'static str;
    const FILE: DataFile;
}

/// Foliage, grass...: the drone flies through.
pub struct NoCollision;

impl Tag for NoCollision {
    const NAME: &str = "no collision";
    const FILE: DataFile = data_file!("tags/no_collision.json");
}

/// Cables, power lines: collide only with the menu's Wire collision on.
pub struct Wire;

impl Tag for Wire {
    const NAME: &str = "wire";
    const FILE: DataFile = data_file!("tags/wires.json");
}

/// Glows, and lights its surroundings through the lightmap, at `gi::EMISSIVE_STRENGTH`.
pub struct Emissive;

impl Tag for Emissive {
    const NAME: &str = "high emissive";
    const FILE: DataFile = data_file!("tags/emissive.json");
}

/// [`Emissive`] at `gi::LOW_EMISSIVE_STRENGTH`. A material is in one of the two lists at most.
pub struct LowEmissive;

impl Tag for LowEmissive {
    const NAME: &str = "low emissive";
    const FILE: DataFile = data_file!("tags/emissive_low.json");
}

/// Receives baked light but lets GI rays through. Its live shadows are unchanged.
pub struct NoGiOcclusion;

impl Tag for NoGiOcclusion {
    const NAME: &str = "no GI occlusion";
    const FILE: DataFile = data_file!("tags/no_gi_occlusion.json");
}

/// Foliage, flags and banners that stand still in the breeze (`world::wind`).
pub struct NoSway;

impl Tag for NoSway {
    const NAME: &str = "no sway";
    const FILE: DataFile = data_file!("tags/no_sway.json");
}

/// Casts no live sun shadow (`world::casters`), e.g. window glass. The GI bake is unchanged.
pub struct NoShadow;

impl Tag for NoShadow {
    const NAME: &str = "no shadow";
    const FILE: DataFile = data_file!("tags/no_shadow.json");
}

/// Shallow level water, clear and in the lightmap (`render::water`).
pub struct Puddles;

impl Tag for Puddles {
    const NAME: &str = "puddle";
    const FILE: DataFile = data_file!("tags/puddles.json");
}

/// The keys of the materials with tag `T`.
#[derive(Resource)]
pub struct Tagged<T: Tag>(BTreeSet<String>, PhantomData<T>);

impl<T: Tag> Tagged<T> {
    pub fn load() -> Self {
        Self(T::FILE.load(), PhantomData)
    }

    pub fn contains(&self, material: &str) -> bool {
        self.0.contains(material)
    }

    /// Tags or untags `material` once the list is saved. Returns whether it is now tagged.
    pub fn toggle(&mut self, material: &str) -> std::io::Result<bool> {
        let mut keys = self.0.clone();
        let tagged = keys.insert(material.to_owned());
        if !tagged {
            keys.remove(material);
        }
        T::FILE.save(&keys)?;
        self.0 = keys;
        Ok(tagged)
    }
}
