@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var motion: texture_2d<f32>;
@group(0) @binding(2) var reactive: texture_2d<f32>;
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(p * 2.0 - 1.0, 0.0, 1.0), vec2f(p.x, 1.0 - p.y));
}
@fragment fn fs(@location(0) uv: vec2f) -> @location(0) vec4f {
    // Interpolate at display pixel centres, then read the corresponding scene texel.
    let size = textureDimensions(motion);
    let i = min(vec2u(uv * vec2f(size)), size - 1u);
    let v = textureLoad(motion, i, 0).xy * vec2f(textureDimensions(motion));
    let mask = textureLoad(reactive, i, 0).r;
    let scene = textureLoad(picture, i, 0).rgb;
    let base = vec3f(dot(scene, vec3f(0.21,0.72,0.07)) * 0.35 + 0.03);
    let direction = v / max(length(v), 0.001);
    // Red right, cyan left, green down, violet up. White for rejected history.
    let ink = vec3f(0.5 + 0.5 * direction.x, 0.5 + 0.5 * direction.y, 0.5 - 0.35 * (direction.x + direction.y));
    let shown = mix(base, ink, saturate(sqrt(length(v)) * 0.45));
    return vec4f(mix(shown, vec3f(1.0), mask * 0.55), 1.0);
}
