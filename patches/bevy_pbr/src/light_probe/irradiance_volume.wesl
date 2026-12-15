import package::light_probe::{light_probe_iterator_new, light_probe_iterator_next};
import package::render::mesh_view_bindings::{
    irradiance_volumes,
    irradiance_volume,
    irradiance_volume_sampler,
    light_probes,
};
import package::render::clustered_forward::ClusterableObjectIndexRanges;

@if(LIGHTMAP) import package::render::mesh_view_types::LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE;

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
    // Find all irradiance volumes that contain the fragment. We're going to
    // accumulate all the irradiance from them in a weighted sum.
    var iterator = light_probe_iterator_new(
        world_position,
        /*is_irradiance_volume=*/ true,
        clusterable_object_index_ranges,
    );

    var total_weight = 0.0;
    var total_irradiance = vec4(0.0);

    while (true) {
        var query_result = light_probe_iterator_next(&iterator);

        // If there was no irradiance volume found, we're done.
        if (query_result.texture_index < 0) {
            break;
        }

        // If we're lightmapped, and the irradiance volume contributes no diffuse
        // light, then bail out.
        @if(LIGHTMAP)
        if ((query_result.flags & LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE) == 0u) {
            continue;
        }

        @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
        let irradiance_volume_texture = irradiance_volumes[query_result.texture_index];
        @else
        let irradiance_volume_texture = irradiance_volume;

        // THPG patch: the app's texture has 2 more Z blocks of DDGI depth moments
        // (mean distance and its square, per face: X in RG and Y in BA of block 3,
        // Z in RG of block 4). The 8 surrounding probes are blended by hand, each
        // weighted by whether it faces the surface and, by Chebyshev's inequality,
        // whether it can see it, so light doesn't bleed through walls.
        // See https://jcgt.org/published/0008/02/01/
        let res = vec3<i32>(textureDimensions(irradiance_volume_texture)) / vec3(1, 2, 5);
        let resolution = vec3<f32>(res);
        let m = query_result.light_from_world;
        // the volume isn't rotated, so this is the probe spacing in metres
        let spacing = 1.0 / (resolution * vec3(m[0][0], m[1][1], m[2][2]));
        // in probes; probe c sits at c + 0.5
        let surface = (m * vec4(world_position, 1.0f)).xyz * resolution + 0.5 * resolution;
        let biased = surface + N * (0.25 * min(spacing.x, min(spacing.y, spacing.z))) / spacing;
        let base = vec3<i32>(floor(biased - 0.5));
        let alpha = clamp(biased - 0.5 - vec3<f32>(base), vec3(0.0), vec3(1.0));
        let neg = select(vec3(0), vec3(1), N < vec3(0.0f)) * res.y;
        let NN = N * N;

        var sum = vec4(0.0);
        var weights = 0.0;
        for (var i = 0; i < 8; i++) {
            let o = vec3(i & 1, (i >> 1) & 1, (i >> 2) & 1);
            let c = clamp(base + o, vec3(0), res - 1);
            let probe = vec3<f32>(c) + 0.5;

            let to_probe = (probe - surface) * spacing;
            let facing = (dot(to_probe / max(length(to_probe), 1e-4), N) + 1.0) * 0.5;
            var weight = facing * facing + 0.2;

            let offset = (biased - probe) * spacing;
            let d = length(offset);
            let dir = offset / max(d, 1e-4);
            let dneg = select(vec3(0), vec3(1), dir < vec3(0.0f)) * res.y;
            let mx = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.x, c.z + 3 * res.z), 0).rg;
            let my = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.y, c.z + 3 * res.z), 0).ba;
            let mz = textureLoad(irradiance_volume_texture, vec3(c.x, c.y + dneg.z, c.z + 4 * res.z), 0).rg;
            let dd = dir * dir;
            let moments = mx * dd.x + my * dd.y + mz * dd.z;
            if (d > moments.x) {
                let variance = max(abs(moments.y - moments.x * moments.x), 0.01);
                let excess = d - moments.x;
                let visible = variance / (variance + excess * excess);
                weight *= max(visible * visible * visible, 0.0);
            }
            weight = max(weight, 1e-6);
            // crush tiny weights, keeping the curve continuous
            if (weight < 0.2) {
                weight *= weight * weight / 0.04;
            }
            let t = select(1.0 - alpha, alpha, o == vec3(1));
            weight *= t.x * t.y * t.z;

            let light =
                textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.x, c.z), 0) * NN.x +
                textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.y, c.z + res.z), 0) * NN.y +
                textureLoad(irradiance_volume_texture, vec3(c.x, c.y + neg.z, c.z + 2 * res.z), 0) * NN.z;
            sum += light * weight;
            weights += weight;
        }
        if (weights > 0.0) {
            sum /= weights;
        }
        total_irradiance += sum * vec4(vec3(query_result.intensity), 1.0) * query_result.weight;

        total_weight += query_result.weight;
    }

    if (total_weight != 0.0) {
        total_irradiance /= total_weight;
    } else {
        total_irradiance.a = 1.0;
    }

    return total_irradiance;
}
