import package::light_probe::transpose_affine_matrix;
import package::render::mesh_view_bindings::{
    irradiance_volumes,
    irradiance_volume,
    light_probes,
};

@if(LIGHTMAP) import package::render::mesh_view_types::LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE;

// THPG patch: probes per brick side of the app's sparse volume. Keep in sync with `render::gi::volume::BRICK`.
const BRICK: i32 = 4;

// THPG patch: sample the four corners of each Z slice together. Keeping
// independent texture reads in flight hides the sparse brick lookup latency.
struct ProbeGrid {
    header: vec4<i32>,
    size: vec3<i32>,
    spacing: vec3<f32>,
}

struct ProbeSample {
    surface: vec3<f32>,
    biased: vec3<f32>,
    base: vec3<i32>,
    alpha: vec3<f32>,
    normal: vec3<f32>,
}

struct ProbeSum {
    light: vec4<f32>,
    weight: f32,
}

fn add_probe(
    texture_index: i32,
    grid: ProbeGrid,
    sample: ProbeSample,
    o: vec3<i32>,
    total: ptr<function, ProbeSum>,
) {
    @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let tex = irradiance_volumes[texture_index];
    @else
    let tex = irradiance_volume;
    let header = grid.header;
    let size = grid.size;
    let spacing = grid.spacing;
    let surface = sample.surface;
    let biased = sample.biased;
    let base = sample.base;
    let alpha = sample.alpha;
    let N = sample.normal;
    let neg = select(vec3(0), vec3(1), N < vec3(0.0f)) * BRICK;
    let NN = N * N;
    // Width and height are powers of two (Volume::shape).
    let shift = firstLeadingBit(vec2<u32>(size.xy));
    let g = clamp(base + o, vec3(0), header.xyz * BRICK - 1);
    let probe = vec3<f32>(g) + 0.5;

    let b = g >> vec3(2u);
    let k = b.x + header.x * (b.y + header.y * b.z);
    let row = k >> shift.x;
    let entry = textureLoad(tex,
        vec3(k & (size.x - 1), row & (size.y - 1), header.w + (row >> shift.y)), 0);
    let c = vec3<i32>(entry.xyz) * vec3(BRICK, 2 * BRICK, 5 * BRICK) + g - b * BRICK;

    let to_probe = (probe - surface) * spacing;
    let facing = (dot(to_probe * inverseSqrt(max(dot(to_probe, to_probe), 1e-8)), N) + 1.0) * 0.5;
    var weight = facing * facing + 0.2;

    let offset = (biased - probe) * spacing;
    let d2 = dot(offset, offset);
    let d = sqrt(d2);
    let dneg = select(vec3(0), vec3(1), offset < vec3(0.0f)) * BRICK;
    let mx = textureLoad(tex, vec3(c.x, c.y + dneg.x, c.z + 3 * BRICK), 0).rg;
    let my = textureLoad(tex, vec3(c.x, c.y + dneg.y, c.z + 3 * BRICK), 0).ba;
    let mz = textureLoad(tex, vec3(c.x, c.y + dneg.z, c.z + 4 * BRICK), 0).rg;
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
        textureLoad(tex, vec3(c.x, c.y + neg.x, c.z), 0) * NN.x +
        textureLoad(tex, vec3(c.x, c.y + neg.y, c.z + BRICK), 0) * NN.y +
        textureLoad(tex, vec3(c.x, c.y + neg.z, c.z + 2 * BRICK), 0) * NN.z;
    (*total).light += light * weight;
    (*total).weight += weight;
}

@if(IRRADIANCE_VOLUMES_ARE_USABLE)

/// See:
/// https://advances.realtimerendering.com/s2006/Mitchell-ShadingInValvesSourceEngine.pdf
/// Slide 28, "Ambient Cube Basis"
fn irradiance_volume_light(
    world_position: vec3<f32>,
    N: vec3<f32>,
) -> vec4<f32> {
    // THPG patch: one irradiance volume covers the map. Its weight cancels
    // on normalization. Preserve the iterator's open bounds and outside value.
    let outside = vec4(0.0, 0.0, 0.0, 1.0);
    if light_probes.irradiance_volume_count == 0 {
        return outside;
    }
    let volume = light_probes.irradiance_volumes[0];
    let m = transpose_affine_matrix(volume.light_from_world_transposed);
    let local = (m * vec4(world_position, 1.0)).xyz;
    if volume.cubemap_index < 0 || any(abs(local) >= vec3(0.5)) {
        return outside;
    }
    @if(LIGHTMAP)
    if ((volume.flags & LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE) == 0u) {
        return outside;
    }

    @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let irradiance_volume_texture = irradiance_volumes[volume.cubemap_index];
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
    let resolution = vec3<f32>(res);
    // the volume isn't rotated, so this is the probe spacing in metres
    let spacing = 1.0 / (resolution * vec3(m[0][0], m[1][1], m[2][2]));
    // in probes; probe c sits at c + 0.5
    let surface = local * resolution + 0.5 * resolution;
    let biased = surface + N * (0.25 * min(spacing.x, min(spacing.y, spacing.z))) / spacing;
    let base = vec3<i32>(floor(biased - 0.5));
    let alpha = clamp(biased - 0.5 - vec3<f32>(base), vec3(0.0), vec3(1.0));
    let grid = ProbeGrid(header, size, spacing);
    let sample = ProbeSample(surface, biased, base, alpha, N);
    var total: ProbeSum;
    for (var z = 0; z < 2; z++) {
        add_probe(volume.cubemap_index, grid, sample, vec3(0, 0, z), &total);
        add_probe(volume.cubemap_index, grid, sample, vec3(1, 0, z), &total);
        add_probe(volume.cubemap_index, grid, sample, vec3(0, 1, z), &total);
        add_probe(volume.cubemap_index, grid, sample, vec3(1, 1, z), &total);
    }
    if (total.weight <= 0.0) {
        return outside;
    }
    return total.light / total.weight * vec4(vec3(volume.intensity), 1.0);
}
