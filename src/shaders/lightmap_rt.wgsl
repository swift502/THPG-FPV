// Opaque full-detail geometry in a single identity instance.
enable wgpu_ray_query;
@group(0) @binding(0) var scene: acceleration_structure;

fn intersect(origin: vec3f, dir: vec3f, far: f32, shadow: bool) -> Hit {
    var query: ray_query;
    let flags = select(RAY_FLAG_NONE, RAY_FLAG_TERMINATE_ON_FIRST_HIT, shadow);
    rayQueryInitialize(&query, scene, RayDesc(flags, 255u, 0.0005, far, origin, dir));
    rayQueryProceed(&query);
    let hit = rayQueryGetCommittedIntersection(&query);
    if hit.kind == RAY_QUERY_INTERSECTION_NONE { return Hit(-1.0,0u); }
    return Hit(hit.t,hit.primitive_index);
}
