//! numbers plate=2 sweep=1
// Plates of metal between the lines, no two quite alike, and a light that runs over all of them.
fn surface(at: Point) -> Look {
    var look = plain(at);
    let cell = floor(at.place.xz / at.my.plate);
    let tone = scatter1(vec3i(vec2i(cell), 3)) - 0.5;
    look.color = at.color * (1.0 + 0.2 * tone);
    look.roughness = at.roughness + 0.2 * tone;
    let wave = fract((at.place.x + 0.6 * at.place.z) / 30.0 - at.time * 0.12);
    let light = smoothstep(0.0, 0.12, wave) * (1.0 - smoothstep(0.12, 0.16, wave));
    look.light = at.light + vec3f(0.02, 0.075, 0.1) * light * at.my.sweep;
    return look;
}
