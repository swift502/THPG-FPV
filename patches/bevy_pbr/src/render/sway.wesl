// THPG patch: a breeze through the foliage. `amount` (the mesh's sway attribute) is how far the vertex may move, in
// metres. The plants lean downwind in slow gusts that roll across the map, and their leaves flutter. A function of
// the vertex's place, the time and the mesh's tag alone, so every pass agrees. A mesh tagged 1 stands still
// (`world::wind`).

const WIND: vec2<f32> = vec2<f32>(0.8, 0.6);

fn sway(p: vec3<f32>, amount: f32, t: f32, tag: u32) -> vec3<f32> {
    if tag != 0u {
        return vec3<f32>(0.0);
    }
    let along = dot(p.xz, WIND);
    let across = dot(p.xz, vec2<f32>(-WIND.y, WIND.x));
    let gust = 0.65 + 0.35 * sin(along * 0.11 - t * 0.84 + sin(across * 0.07 + t * 0.156));
    let lean = 0.35 + 0.5 * sin(t * 2.04 - along * 0.35 + across * 0.2) + 0.15 * sin(t * 3.48 - along * 0.6);
    let flutter = sin(vec3<f32>(t * 6.12, t * 7.56, t * 5.28) + p.yzx * 3.7 + p.zxy * 1.9);
    return amount * gust * (vec3<f32>(WIND.x, 0.0, WIND.y) * lean + 0.15 * flutter);
}
