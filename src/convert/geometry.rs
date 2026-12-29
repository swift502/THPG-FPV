//! Vectors, bounds and grouping shared by the converter's mesh code.

use indexmap::IndexMap;

pub type Vec3 = [f64; 3];

/// Axis-aligned bounds: min, max.
pub type Bounds = (Vec3, Vec3);

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| a[k] - b[k])
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}

/// `v` at length 1; zero stays zero.
pub fn unit(v: Vec3) -> Vec3 {
    let len = length(v);
    if len > 0.0 { v.map(|x| x / len) } else { v }
}

/// The squared distance from `p` to a box, 0 inside.
pub fn box_distance2(p: Vec3, (lo, hi): Bounds) -> f64 {
    let d: Vec3 = std::array::from_fn(|k| (lo[k] - p[k]).max(p[k] - hi[k]).max(0.0));
    dot(d, d)
}

/// The squared distance from `p` to a triangle.
pub fn triangle_distance2(p: Vec3, [a, b, c]: [Vec3; 3]) -> f64 {
    let n = cross(sub(b, a), sub(c, a));
    let edges = [(a, b), (b, c), (c, a)];
    let inside = edges
        .iter()
        .all(|&(u, v)| dot(cross(sub(v, u), sub(p, u)), n) >= 0.0);
    if inside && dot(n, n) > 0.0 {
        return dot(sub(p, a), n).powi(2) / dot(n, n);
    }
    edges
        .iter()
        .map(|&(u, v)| {
            let (e, w) = (sub(v, u), sub(p, u));
            let t = (dot(w, e) / dot(e, e).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            let d: Vec3 = std::array::from_fn(|k| w[k] - t * e[k]);
            dot(d, d)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Vertex `i` of a flat position list.
pub fn point(positions: &[f64], i: usize) -> Vec3 {
    [positions[3 * i], positions[3 * i + 1], positions[3 * i + 2]]
}

/// The bounds of some points; without any, min is infinite and max is minus infinite.
pub fn bounds(points: impl IntoIterator<Item = Vec3>) -> Bounds {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// The middle of some bounds.
pub fn centre((lo, hi): Bounds) -> Vec3 {
    std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0)
}

/// Numbers joined into groups (a union-find).
pub struct Groups(Vec<usize>);

impl Groups {
    /// `0..n`, each on its own.
    pub fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    /// The number standing for `i`'s group.
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    pub fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }

    /// Joins the vertices of each triangle; `id`: the number of a vertex.
    pub fn join_triangles(&mut self, triangles: &[[u32; 3]], id: impl Fn(u32) -> usize) {
        for &[a, b, c] in triangles {
            self.join(id(a), id(b));
            self.join(id(a), id(c));
        }
    }

    /// The items by the group of their number, in the order the groups first appear.
    pub fn collect<T>(&mut self, items: impl IntoIterator<Item = (usize, T)>) -> Vec<Vec<T>> {
        let mut groups = IndexMap::<usize, Vec<T>>::new();
        for (i, item) in items {
            groups.entry(self.root(i)).or_default().push(item);
        }
        groups.into_values().collect()
    }
}

/// The vertices of each connected piece of a mesh with `count` vertices, unused ones left out.
pub fn connected_vertices(count: usize, triangles: &[[u32; 3]]) -> Vec<Vec<usize>> {
    let mut groups = Groups::new(count);
    groups.join_triangles(triangles, |v| v as usize);
    let mut used = vec![false; count];
    for &v in triangles.as_flattened() {
        used[v as usize] = true;
    }
    groups.collect((0..count).filter(|&v| used[v]).map(|v| (v, v)))
}
