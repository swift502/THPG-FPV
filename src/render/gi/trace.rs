//! The bake's ray tracer: light arriving at a probe from the sun, the sky and lit surfaces, traced against the
//! world's triangles.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bevy::{light::light_consts::lux, prelude::*};
use parry3d::{
    query::{Ray, RayCast},
    shape::CompositeShapeRef,
};
use rayon::prelude::*;

use super::{
    GiSettings,
    geometry::ZoneGeo,
    volume::{Probe, SLOTS, Volume},
};
use crate::render::sky::SunAngles;

/// Furthest a probe's ray looks for geometry, and a shadow ray for an occluder.
const PROBE_RAY: f32 = 300.0;
const SHADOW_RAY: f32 = 5000.0;
/// How far off a hit surface its shadow ray starts.
const SURFACE_OFFSET: f32 = 0.05;

/// Everything a bake reads, snapshotted on the main thread.
pub(super) struct Scene {
    zones: Vec<Arc<ZoneGeo>>,
    /// Per zone, the albedo of each of its meshes.
    albedo: Vec<Arc<Vec<Vec3>>>,
    to_sun: Vec3,
    /// Sunlight after the atmosphere, on a surface facing it, divided by π.
    sun: Vec3,
    /// Sky radiance at the horizon and the zenith.
    horizon: Vec3,
    zenith: Vec3,
    /// A probe seeing more backfaces than this is inside geometry: its neighbours fill it in.
    max_backfaces: f32,
    /// A probe with a backface closer than this is behind a wall or under a floor.
    near: f32,
    /// Depth moments clamp distances to this.
    pub range: f32,
    rays: usize,
}

struct Hit {
    t: f32,
    normal: Vec3,
    back: bool,
    albedo: Vec3,
}

impl Scene {
    /// A rough model of the atmosphere's light: the sun dimmed by the air it crosses, a sky brightening with the
    /// sun's height.
    pub fn new(
        zones: Vec<Arc<ZoneGeo>>,
        albedo: Vec<Arc<Vec<Vec3>>>,
        sun: SunAngles,
        settings: &GiSettings,
        spacing: Vec3,
    ) -> Self {
        let to_sun = sun.to_sun();
        let height = to_sun.y.max(0.0);
        let airmass = 1.0 / height.max(0.05);
        let transmittance = (-Vec3::new(0.06, 0.1, 0.2) * airmass).exp();
        let raw = lux::RAW_SUNLIGHT / std::f32::consts::PI;
        let sky = settings.sky * (0.15 * raw * height.sqrt() + 1.0);
        Self {
            zones,
            albedo,
            to_sun,
            sun: if to_sun.y > 0.0 {
                raw * transmittance
            } else {
                Vec3::ZERO
            },
            horizon: sky * Vec3::new(1.0, 1.0, 1.05),
            zenith: sky * Vec3::new(0.6, 0.8, 1.2),
            max_backfaces: settings.backfaces,
            near: spacing.max_element(),
            range: 1.5 * spacing.length(),
            rays: settings.rays as usize,
        }
    }

    fn trace(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<Hit> {
        let ray = Ray::new(origin, dir);
        let mut best: Option<Hit> = None;
        for (zone, albedo) in self.zones.iter().zip(&self.albedo) {
            let limit = best.as_ref().map_or(max, |h| h.t);
            if zone.aabb.cast_local_ray(&ray, limit, true).is_none() {
                continue;
            }
            let Some((tri, hit)) =
                CompositeShapeRef(&zone.mesh).cast_local_ray_and_get_normal(&ray, limit, false)
            else {
                continue;
            };
            let [a, b, c] = zone.mesh.indices()[tri as usize];
            let v = zone.mesh.vertices();
            let n = (v[b as usize] - v[a as usize])
                .cross(v[c as usize] - v[a as usize])
                .normalize_or_zero();
            let back = n.dot(dir) > 0.0;
            best = Some(Hit {
                t: hit.time_of_impact,
                normal: if back { -n } else { n },
                back,
                albedo: albedo[zone.tri_slot[tri as usize] as usize],
            });
        }
        best
    }

    fn occluded(&self, origin: Vec3, dir: Vec3) -> bool {
        let ray = Ray::new(origin, dir);
        self.zones.iter().any(|z| {
            z.aabb.cast_local_ray(&ray, SHADOW_RAY, true).is_some()
                && z.mesh.intersects_local_ray(&ray, SHADOW_RAY)
        })
    }

    fn sky(&self, dir: Vec3) -> Vec3 {
        if dir.y >= 0.0 {
            self.horizon.lerp(self.zenith, dir.y.sqrt())
        } else {
            // escaped under the map: ground lit by the sun and sky
            0.3 * (self.sun * self.to_sun.y.max(0.0) + self.horizon)
        }
    }

    /// Light arriving at `p` from each side, plus whether `p` is inside geometry.
    /// Light bouncing off hit surfaces comes from `bounce`, the volume as baked so far.
    fn probe(&self, p: Vec3, seed: u32, dirs: &[Vec3], bounce: Option<&Volume>) -> (Probe, bool) {
        let rotation = random_rotation(seed);
        let mut faces = [Vec4::ZERO; 6];
        // per face: weight, weighted distance, weighted squared distance
        let mut moments = [Vec3::ZERO; 6];
        let mut backfaces = 0;
        let mut behind = false;
        for &d in dirs {
            let d = rotation * d;
            let hit = self.trace(p, d, PROBE_RAY);
            let t = hit.as_ref().map_or(self.range, |h| h.t.min(self.range));
            let light = match hit {
                None => self.sky(d).extend(1.0),
                Some(hit) => {
                    backfaces += hit.back as u32;
                    behind |= hit.back && hit.t < self.near;
                    let x = p + d * hit.t + hit.normal * SURFACE_OFFSET;
                    let facing = hit.normal.dot(self.to_sun);
                    let sun = if facing > 0.0 && !self.occluded(x, self.to_sun) {
                        self.sun * facing
                    } else {
                        Vec3::ZERO
                    };
                    let bounce = match bounce {
                        Some(volume) => volume.sample(x, hit.normal),
                        None => 0.5 * self.horizon.lerp(self.zenith, 0.5),
                    };
                    (hit.albedo * (sun + bounce)).extend(0.0)
                }
            };
            for axis in 0..3 {
                let c = d[axis];
                let f = 2 * axis + (c < 0.0) as usize;
                faces[f] += light * c.abs();
                moments[f] += c * c * Vec3::new(1.0, t, t * t);
            }
        }
        let n = dirs.len() as f32;
        let faces = faces.map(|f| (f * 4.0 / n).min(Vec4::new(f32::MAX, f32::MAX, f32::MAX, 1.0)));
        let m = moments.map(|m| {
            if m.x > 0.0 {
                m.yz() / m.x
            } else {
                Vec2::new(self.range, self.range * self.range)
            }
        });
        let mut probe = [Vec4::ZERO; SLOTS];
        probe[..6].copy_from_slice(&faces);
        for h in 0..2 {
            probe[6 + h] = Vec4::new(m[h].x, m[h].y, m[2 + h].x, m[2 + h].y);
            probe[8 + h] = Vec4::new(m[4 + h].x, m[4 + h].y, 0.0, 0.0);
        }
        (probe, behind || backfaces as f32 / n > self.max_backfaces)
    }

    /// Bakes probes at `(position, seed)` in parallel; `None` when cancelled.
    pub fn probes(
        &self,
        points: &[(Vec3, u32)],
        bounce: Option<&Volume>,
        cancel: &AtomicBool,
    ) -> Option<Vec<(Probe, bool)>> {
        let dirs = fibonacci_sphere(self.rays);
        let probes = points
            .par_iter()
            .map(|&(p, seed)| {
                if cancel.load(Ordering::Relaxed) {
                    return ([Vec4::ZERO; SLOTS], false);
                }
                self.probe(p, seed, &dirs, bounce)
            })
            .collect();
        (!cancel.load(Ordering::Relaxed)).then_some(probes)
    }
}

fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277803737);
    (w >> 22) ^ w
}

/// Uniformly random (Shoemake), so each probe's rays point in their own directions.
fn random_rotation(seed: u32) -> Quat {
    let a = pcg(seed);
    let b = pcg(a);
    let c = pcg(b);
    let [u1, u2, u3] = [a, b, c].map(|x| x as f32 / u32::MAX as f32);
    let (s, t) = ((1.0 - u1).sqrt(), u1.sqrt());
    let tau = std::f32::consts::TAU;
    Quat::from_xyzw(
        s * (tau * u2).sin(),
        s * (tau * u2).cos(),
        t * (tau * u3).sin(),
        t * (tau * u3).cos(),
    )
}

/// `n` directions spread evenly over the sphere.
fn fibonacci_sphere(n: usize) -> Vec<Vec3> {
    (0..n)
        .map(|i| {
            let y = 1.0 - (2.0 * i as f32 + 1.0) / n as f32;
            let r = (1.0 - y * y).sqrt();
            let phi = i as f32 * 2.399_963;
            Vec3::new(r * phi.cos(), y, r * phi.sin())
        })
        .collect()
}
