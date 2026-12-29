//! Traffic lights and pedestrian crossing signals. They are in no zone: Z_VEHICLES holds their master objects and the
//! nodes placing them all over the map. Each placement goes to the segment with the nearest level geometry, the pole
//! or arm it hangs on.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use rayon::prelude::*;

use super::{
    geometry::{Vec3, bounds, box_distance2, point, triangle_distance2},
    pak::Archive,
    qb::{Qb, Value},
    rules::{self, Instance, WorldState},
    scene,
};

pub struct Street {
    /// The archive with the masters.
    pub archive: Archive,
    /// The placements of each segment.
    pub placements: HashMap<String, Vec<Instance>>,
}

impl Street {
    pub fn load(zones_dir: &Path, world: &WorldState, segments: &[String]) -> Result<Self, String> {
        let archive = Archive::load(zones_dir, "Z_VEHICLES");
        let mut nodes = Vec::new();
        if let Some(nqb) = archive.file(".nqb") {
            for global in Qb::parse(nqb)?.globals.into_values() {
                if let Value::Array(a) = global {
                    nodes.extend(a);
                }
            }
        }
        let instances = rules::node_instances(&nodes, world, &HashSet::new(), &HashMap::new());
        let distances: Vec<Vec<f64>> = segments
            .par_iter()
            .map(|segment| {
                let triangles = level_triangles(&Archive::load(zones_dir, segment));
                instances
                    .iter()
                    .map(|i| distance2(i.pos, &triangles))
                    .collect()
            })
            .collect();
        let mut placements: HashMap<String, Vec<Instance>> = HashMap::new();
        for (k, instance) in instances.into_iter().enumerate() {
            let nearest = segments
                .iter()
                .zip(&distances)
                .min_by(|(_, a), (_, b)| a[k].total_cmp(&b[k]));
            if let Some((segment, _)) = nearest {
                placements
                    .entry(segment.clone())
                    .or_default()
                    .push(instance);
            }
        }
        Ok(Self {
            archive,
            placements,
        })
    }
}

/// The triangles of the objects created at level start.
fn level_triangles(archive: &Archive) -> Vec<[Vec3; 3]> {
    let Some(scn) = archive.file(".scn") else {
        return Vec::new();
    };
    let vertices = archive.data(".scv");
    let mut out = Vec::new();
    for object in scene::objects(scn).iter().filter(|o| o.created) {
        for rec in &object.meshes {
            let (p, indices) = scene::decode_positions(rec, vertices);
            let triangles = indices.as_chunks::<3>().0;
            out.extend(triangles.iter().map(|t| t.map(|i| point(&p, i as usize))));
        }
    }
    out
}

/// The squared distance from `p` to the nearest triangle.
fn distance2(p: Vec3, triangles: &[[Vec3; 3]]) -> f64 {
    triangles.iter().fold(f64::INFINITY, |nearest, &t| {
        // the bounds first: most triangles are far away
        if box_distance2(p, bounds(t)) < nearest {
            nearest.min(triangle_distance2(p, t))
        } else {
            nearest
        }
    })
}
