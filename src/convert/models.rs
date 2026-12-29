//! The knockable props' models (chairs, tables, cones, trash cans): each a scene of its own (.mdl) with its vertices
//! and textures, packed in GLOBAL or in a zone's archive under the model's name. `gameobject` nodes place them by that
//! name (their `type`); the game's physics moves them, ours are fixed.

use std::{collections::HashMap, path::Path};

use rayon::prelude::*;

use super::{
    geometry::{bounds, point},
    pak::{Archive, qbkey},
    scene,
};

/// Models whose longest side is shorter than this (metres) are left out: cans, bottles, cups, litter. Cardboard boxes
/// (0.9 m) stay.
const MIN_SIZE: f64 = 0.5;

pub struct Model {
    /// The model's files, under the extensions a zone's scene has.
    pub archive: Archive,
    /// The owner of its scene object.
    pub object: u32,
}

/// Models by name, from GLOBAL first, then the zones' archives.
pub fn load(zones_dir: &Path, zones: &[String]) -> HashMap<u32, Model> {
    let mut paks = vec!["GLOBAL"];
    paks.extend(zones.iter().map(String::as_str));
    let models: Vec<Vec<(u32, Model)>> = paks
        .par_iter()
        .map(|pak| {
            Archive::embedded(zones_dir, pak)
                .into_iter()
                .filter_map(|(name, archive)| Some((name, Model::new(name, archive)?)))
                .collect()
        })
        .collect();
    let mut out = HashMap::new();
    for (name, model) in models.into_iter().flatten() {
        out.entry(name).or_insert(model);
    }
    out
}

impl Model {
    /// None for files that aren't a model's, a copy without its vertices (the .mdv in the main pak is not them), and
    /// small models.
    fn new(name: u32, mut archive: Archive) -> Option<Self> {
        let scene = archive.files.remove(&qbkey(".mdl"))?;
        let vertices = archive.vram.remove(&qbkey(".mdv"))?;
        let objects = scene::objects(&scene);
        let positions: Vec<f64> = objects
            .iter()
            .flat_map(|o| &o.meshes)
            .flat_map(|rec| scene::decode_positions(rec, &vertices).0)
            .collect();
        let (lo, hi) = bounds((0..positions.len() / 3).map(|i| point(&positions, i)));
        if (0..3).all(|k| hi[k] - lo[k] < MIN_SIZE) {
            return None;
        }
        archive.files.insert(qbkey(".scn"), scene);
        archive.vram.insert(qbkey(".scv"), vertices);
        // a lone object need not be named as its model is
        let object = match &objects[..] {
            [only] => only.owner,
            _ => name,
        };
        Some(Self { archive, object })
    }
}
