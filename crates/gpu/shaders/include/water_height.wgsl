fn height_of(i: i32) -> f32 {
    return materials[MATERIAL].heights[i >> 2u][i & 3];
}
// The phase of a wave, and its length.
fn phase(place: vec3f, wave: vec4f) -> f32 {
    return world_phase(place, vec3f(wave.x, 0.0, wave.y), TAU) - wave.z * frame.time + wave.w;
}

fn water_height(place: vec3f, spacing: f32) -> f32 {
    let m = materials[MATERIAL];
    var lift = 0.0;
    for (var i = 0; i < 5; i++) {
        let wave = m.waves[i];
        let up = 0.5 + 0.5 * sin(phase(place, wave));
        lift += height_of(i) * (up * up - 0.375) * (1.0 - smoothstep(0.12, 0.3, spacing * length(wave.xy) / TAU));
    }
    return lift;
}

// A ray leaving water must start inside this pool. A viewer below a
// ledge can be outside its footprint or lower than its bed.
fn outside_pool(eye: vec3f, depth: f32) -> bool {
    let m = materials[MATERIAL];
    let p = eye.xz / m.extent;
    return eye.y < -depth || select(any(abs(p) > vec2f(1.0)), dot(p, p) > 1.0, m.round != 0u);
}
