// Stackless depth-first traversal for GPUs without Vulkan ray queries.
struct Node {
    lo: vec3f,
    end: u32,
    hi: vec3f,
    face: u32,
}

@group(0) @binding(0) var<storage, read> nodes: array<Node>;

fn intersect(origin: vec3f, dir: vec3f, far: f32, shadow: bool) -> Hit {
    let inv = 1.0 / select(dir, vec3f(1e-20), abs(dir)<vec3f(1e-20));
    var closest = Hit(far,0u);
    var index = 0u;
    while index < arrayLength(&nodes) {
        let node = nodes[index];
        let a = (node.lo-origin)*inv;
        let b = (node.hi-origin)*inv;
        let near = min(a,b);
        let out = max(a,b);
        if max(max(near.x,near.y),max(near.z,0.0005)) > min(min(out.x,out.y),min(out.z,closest.distance)) {
            index=node.end;
            continue;
        }
        index++;
        if node.face==0u {continue;}
        let tri = triangles[node.face-1u];
        let e = tri.b.xyz-tri.a.xyz;
        let f = tri.c.xyz-tri.a.xyz;
        let p = cross(dir,f);
        let det = dot(e,p);
        if abs(det)<1e-10 { continue; }
        let t = origin-tri.a.xyz;
        let u = dot(t,p)/det;
        let q = cross(t,e);
        let v = dot(dir,q)/det;
        if u<0.0 || v<0.0 || u+v>1.0 { continue; }
        let d = dot(f,q)/det;
        if d>0.0005 && d<closest.distance {
            closest = Hit(d,node.face-1u);
            if shadow { return closest; }
        }
    }
    if closest.distance == far {return Hit(-1.0,0u);}
    return closest;
}
