//! Material keys used by the lightmapper. Dev builds edit these lists in
//! tagging mode. Release builds use the embedded copies.

use std::collections::BTreeSet;

use bevy::prelude::*;

use crate::paths;

#[derive(Resource, Default)]
pub(crate) struct EmissiveMaterials(pub BTreeSet<String>);

impl EmissiveMaterials {
    const FILE: &str = "emissive.json";

    pub(super) fn load() -> Self {
        Self(load(
            Self::FILE,
            include_str!("../../../data/emissive.json"),
        ))
    }

    #[cfg(feature = "dev")]
    pub fn toggle(&mut self, material: &str) -> std::io::Result<bool> {
        toggle(&mut self.0, Self::FILE, material)
    }
}

/// Receives baked light but lets GI rays pass through. Live shadows are unchanged.
#[derive(Resource, Default)]
pub(crate) struct NoGiOcclusion(pub BTreeSet<String>);

impl NoGiOcclusion {
    const FILE: &str = "no_gi_occlusion.json";

    pub(super) fn load() -> Self {
        Self(load(
            Self::FILE,
            include_str!("../../../data/no_gi_occlusion.json"),
        ))
    }

    #[cfg(feature = "dev")]
    pub fn toggle(&mut self, material: &str) -> std::io::Result<bool> {
        toggle(&mut self.0, Self::FILE, material)
    }
}

fn load(file: &str, embedded: &str) -> BTreeSet<String> {
    serde_json::from_str(&paths::read_data(file, embedded)).unwrap_or_default()
}

#[cfg(feature = "dev")]
fn toggle(list: &mut BTreeSet<String>, file: &str, material: &str) -> std::io::Result<bool> {
    let mut next = list.clone();
    let on = !next.remove(material);
    if on {
        next.insert(material.to_owned());
    }
    let json = serde_json::to_string_pretty(&next)?;
    paths::write_data(file, json + "\n")?;
    *list = next;
    Ok(on)
}
