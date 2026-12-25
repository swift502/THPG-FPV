//! The ray scene on the GPU: one acceleration structure over the casters for Vulkan ray queries, or a linear BVH with a
//! skip link per subtree for adapters without them (`lightmap_rt.wgsl`, `lightmap_bvh.wgsl`).

use bevy::prelude::*;
use wgpu::{util::DeviceExt, *};

use super::atlas::{Atlas, Triangle};

pub(super) enum Scene {
    Hardware(Tlas),
    Compute(Buffer),
}

impl Scene {
    pub fn binding(&self) -> BindingResource<'_> {
        match self {
            Self::Hardware(t) => t.as_binding(),
            Self::Compute(b) => b.as_entire_binding(),
        }
    }

    pub fn build(
        device: &Device,
        queue: &Queue,
        atlas: &Atlas,
        vertices: &Buffer,
        rt: bool,
    ) -> Self {
        if !rt {
            let mut nodes = Vec::with_capacity(atlas.casters * 2);
            let mut ids: Vec<_> = (0..atlas.casters as u32).collect();
            bvh(&mut nodes, &atlas.triangles, &mut ids);
            return Self::Compute(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Lightmap BVH"),
                contents: bytemuck::cast_slice(&nodes),
                usage: BufferUsages::STORAGE,
            }));
        }
        let size = BlasTriangleGeometrySizeDescriptor {
            vertex_format: VertexFormat::Float32x3,
            vertex_count: atlas.casters as u32 * 3,
            index_format: None,
            index_count: None,
            flags: AccelerationStructureGeometryFlags::OPAQUE,
        };
        let flags = AccelerationStructureFlags::PREFER_FAST_TRACE;
        let update_mode = AccelerationStructureUpdateMode::Build;
        let blas = device.create_blas(
            &CreateBlasDescriptor {
                label: Some("Lightmap triangles"),
                flags,
                update_mode,
            },
            BlasGeometrySizeDescriptors::Triangles {
                descriptors: vec![size.clone()],
            },
        );
        let mut tlas = device.create_tlas(&CreateTlasDescriptor {
            label: Some("Lightmap scene"),
            flags,
            update_mode,
            max_instances: 1,
        });
        tlas[0] = Some(TlasInstance::new(
            &blas,
            [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.],
            0,
            255,
        ));
        let geometry = BlasTriangleGeometry {
            size: &size,
            vertex_buffer: vertices,
            first_vertex: 0,
            vertex_stride: 16,
            index_buffer: None,
            first_index: None,
            transform_buffer: None,
            transform_buffer_offset: None,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.build_acceleration_structures(
            &[BlasBuildEntry {
                blas: &blas,
                geometry: BlasGeometries::TriangleGeometries(vec![geometry]),
            }],
            [&tlas],
        );
        queue.submit([encoder.finish()]);
        Self::Hardware(tlas)
    }
}

/// Appends the BVH of the triangles `ids`, depth first: `Node` in `lightmap_bvh.wgsl`. A leaf holds one triangle. On a
/// hit an inner node goes on to its first child, on a miss it jumps past both.
fn bvh(nodes: &mut Vec<[u32; 8]>, triangles: &[Triangle], ids: &mut [u32]) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &id in ids.iter() {
        for p in &triangles[id as usize] {
            let v = Vec3::from_slice(p);
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let at = nodes.len();
    nodes.push([0; 8]);
    let face = if ids.len() == 1 {
        ids[0] + 1
    } else {
        let axis = (hi - lo).max_position();
        let mid = ids.len() / 2;
        let centre = |i: &u32| triangles[*i as usize].iter().map(|p| p[axis]).sum::<f32>();
        ids.select_nth_unstable_by(mid, |a, b| centre(a).total_cmp(&centre(b)));
        let (left, right) = ids.split_at_mut(mid);
        bvh(nodes, triangles, left);
        bvh(nodes, triangles, right);
        0
    };
    lo -= Vec3::splat(0.0001);
    hi += Vec3::splat(0.0001);
    nodes[at] = [
        lo.x.to_bits(),
        lo.y.to_bits(),
        lo.z.to_bits(),
        nodes.len() as u32,
        hi.x.to_bits(),
        hi.y.to_bits(),
        hi.z.to_bits(),
        face,
    ];
}
