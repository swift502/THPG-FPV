//! Material tags: lists of material keys in `data/` (see `paths`), one [`Tagged`] resource per [`Tag`]. Tagging mode
//! (`inspect::tagging`, dev builds) edits them.

use std::{collections::BTreeSet, marker::PhantomData};

use bevy::prelude::*;

use crate::paths;

pub fn plugin(app: &mut App) {
    app.insert_resource(Tagged::<NoCollision>::load())
        .insert_resource(Tagged::<Wire>::load())
        .insert_resource(Tagged::<Emissive>::load())
        .insert_resource(Tagged::<LowEmissive>::load())
        .insert_resource(Tagged::<NoGiOcclusion>::load())
        .insert_resource(Tagged::<NoSway>::load())
        .insert_resource(Tagged::<NoShadow>::load());
}

/// What a list of materials means, and its data file.
pub trait Tag: Send + Sync + 'static {
    /// As inspection shows it.
    const NAME: &'static str;
    const FILE: &'static str;
    /// The built-in list.
    const DEFAULT: &'static [u8];
}

/// Foliage, grass...: the drone flies through.
pub struct NoCollision;

impl Tag for NoCollision {
    const NAME: &'static str = "no collision";
    const FILE: &'static str = "no_collision.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/no_collision.json");
}

/// Cables, power lines: collide only with the menu's Wire collision on.
pub struct Wire;

impl Tag for Wire {
    const NAME: &'static str = "wire";
    const FILE: &'static str = "wires.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/wires.json");
}

/// Glows, and lights its surroundings through the lightmap, at the menu's high strength.
pub struct Emissive;

impl Tag for Emissive {
    const NAME: &'static str = "high emissive";
    const FILE: &'static str = "emissive.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/emissive.json");
}

/// [`Emissive`] at the menu's low strength. A material is in one of the two lists at most.
pub struct LowEmissive;

impl Tag for LowEmissive {
    const NAME: &'static str = "low emissive";
    const FILE: &'static str = "emissive_low.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/emissive_low.json");
}

/// Receives baked light but lets GI rays through. Its live shadows are unchanged.
pub struct NoGiOcclusion;

impl Tag for NoGiOcclusion {
    const NAME: &'static str = "no GI occlusion";
    const FILE: &'static str = "no_gi_occlusion.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/no_gi_occlusion.json");
}

/// Foliage, flags and banners that stand still in the breeze (`world::wind`).
pub struct NoSway;

impl Tag for NoSway {
    const NAME: &'static str = "no sway";
    const FILE: &'static str = "no_sway.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/no_sway.json");
}

/// Casts no live sun shadow (`world::casters`), e.g. window glass. The GI bake is unchanged.
pub struct NoShadow;

impl Tag for NoShadow {
    const NAME: &'static str = "no shadow";
    const FILE: &'static str = "no_shadow.json";
    const DEFAULT: &'static [u8] = include_bytes!("../../data/no_shadow.json");
}

/// The keys of the materials with tag `T`.
#[derive(Resource)]
pub struct Tagged<T: Tag>(BTreeSet<String>, PhantomData<T>);

impl<T: Tag> Tagged<T> {
    pub fn load() -> Self {
        Self(paths::read_json(T::FILE, T::DEFAULT), PhantomData)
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
        paths::write_json(T::FILE, &keys)?;
        self.0 = keys;
        Ok(tagged)
    }
}
