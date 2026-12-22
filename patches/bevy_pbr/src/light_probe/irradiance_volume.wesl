import package::light_probe::{light_probe_iterator_new, light_probe_iterator_next};
import package::render::mesh_view_bindings::{
    irradiance_volumes,
    irradiance_volume,
    irradiance_volume_sampler,
    light_probes,
};
import package::render::clustered_forward::ClusterableObjectIndexRanges;

@if(LIGHTMAP) import package::render::mesh_view_types::LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE;

// THPG patch: probes per brick side of the app's sparse volume. Keep in sync with `render::gi::volume::BRICK`.
const BRICK: i32 = 4;

@if(IRRADIANCE_VOLUMES_ARE_USABLE)

/// See:
/// https://advances.realtimerendering.com/s2006/Mitchell-ShadingInValvesSourceEngine.pdf
/// Slide 28, "Ambient Cube Basis"
fn irradiance_volume_light(
    world_position: vec3<f32>,
    N: vec3<f32>,
    clusterable_object_index_ranges: ptr<function, ClusterableObjectIndexRanges>,
) -> vec4<f32> {
    // THPG patch: returns alpha too (the app stores sky visibility there), and 1 outside every volume
    var iterator = light_probe_iterator_new(
        world_position,
        /*is_irradiance_volume=*/ true,
        clusterable_object_index_ranges,
    );

    // THPG patch: only one volume covers the map. Its weight cancels on normalization.
    let query_result = light_probe_iterator_next(&iterator);
    let outside = vec4(0.0, 0.0, 0.0, 1.0);
    if query_result.texture_index < 0 {
        return outside;
    }
    @if(LIGHTMAP)
    if ((query_result.flags & LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE) == 0u) {
        return outside;
    }

    @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let irradiance_volume_texture = irradiance_volumes[query_result.texture_index];
    @else
    let irradiance_volume_texture = irradiance_volume;

    // THPG patch: the app's volume is sparse (see `render::gi::volume::Volume`): bricks of
    // BRICK³ probes in an atlas, an index of the grid's bricks after it in Z, and a
    // header in the last texel (bricks per axis, the index's first Z). Each brick's
    // block holds Y doubled (positive faces, then negative) and Z quintupled: light
    // X, Y, Z, then DDGI depth moments (mean distance and its square, per face: X in
    // RG and Y in BA of block 3, Z in RG of block 4). The 8 surrounding probes are
    // blended by hand, each weighted by whether it faces the surface and, by
    // Chebyshev's inequality, whether it can see it, so light doesn't bleed through
    // walls; probes of missing bricks are skipped.
    // See https://jcgt.org/published/0008/02/01/
    let size = vec3<i32>(textureDimensions(irradiance_volume_texture));
    let header = vec4<i32>(textureLoad(irradiance_volume_texture, size - 1, 0));
    let res = header.xyz * BRICK;
    let index_z = header.w;
    // Width and height are powers of two (Volume::shape).
    let shift = firstLeadingBit(vec2<u32>(size.xy));
    let resolution = vec3<f32>(res);
    let m = query_result.light_from_world;
    // the volume isn't rotated, so this is the probe spacing in metres
    let spacing = 1.0 / (resolution * vec3(m[0][0], m[1][1], m[2][2]));
    // in probes; probe c sits at c + 0.5
    let surface = (m * vec4(world_position, 1.0f)).xyz * resolution + 0.5 * resolution;
    let biased = surface + N * (0.25 * min(spacing.x, min(spacing.y, spacing.z))) / spacing;
    let base = vec3<i32>(floor(biased - 0.5));
    let alpha = clamp(biased - 0.5 - vec3<f32>(base), vec3(0.0), vec3(1.0));
    let neg = select(vec3(0), vec3(1), N < vec3(0.0f)) * BRICK;
    let NN = N * N;

    var sum = vec4(0.0);
    var weights = 0.0;
    for (var i = 0; i < 8; i++) {
        let o = vec3(i & 1, (i >> 1) & 1, (i >> 2) & 1);
        let g = clamp(base + o, vec3(0), res - 1);
        let probe = vec3<f32>(g) + 0.5;

        let b = g >> vec3(2u);
        let k = b.x + header.x * (b.y + header.y * b.z);
        let row = k >> shift.x;
        let entry = textureLoad(irradiance_volume_texture,
            vec3(k & (size.x - 1), row & (size.y - 1), index_z + (row >> shift.y)), 0);
        let c = vec3<i32>(entry.xyz) * vec3(BRICK, 2 * BRICK, 5 * BRICK) + g - b * BRICK;

        let to_probe = (probe - surface) * spacing;
        let facing = (dot(to_probe * inverseSqrt(max(dot(to_probe, to_probe), 1e-8)), N) + 1.0) * 0.5;
        var weight = facing * facing + 0.2;

        let offset = (biased - probe) * spacing;
        let d2 = dot(offset, offset);
        let d = sqrt(d2);
        let dneg = select(vec3(0), vec3(1), offset < vec3(0.0f)) * BRICK;
        let mx = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.x, c.z + 3 * BRICK), 0).rg;
        let my = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.y, c.z + 3 * BRICK), 0).ba;
        let mz = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.z, c.z + 4 * BRICK), 0).rg;
        let dd = offset * offset / max(d2, 1e-8);
        let moments = mx * dd.x + my * dd.y + mz * dd.z;
        let variance = max(abs(moments.y - moments.x * moments.x), 0.01);
        let excess = max(d - moments.x, 0.0);
        let visible = variance / (variance + excess * excess);
        weight = max(weight * visible * visible * visible, 1e-6);
        // Crush tiny weights continuously. Empty bricks have entry.a = 0.
        weight *= min(weight * weight / 0.04, 1.0);
        let t = select(1.0 - alpha, alpha, o == vec3(1));
        weight *= t.x * t.y * t.z * entry.a;

        let light =
            textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.x, c.z), 0) * NN.x +
            textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.y, c.z + BRICK), 0) * NN.y +
            textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.z, c.z + 2 * BRICK), 0) * NN.z;
        sum += light * weight;
        weights += weight;
    }
    if (weights <= 0.0) {
        return outside;
    }
    return sum / weights * vec4(vec3(query_result.intensity), 1.0);
}
