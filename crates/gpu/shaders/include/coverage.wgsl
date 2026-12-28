// Where the four samples of a pixel lie, from its middle, on every graphics card.
const SAMPLES = array<vec2f, 4>(vec2f(-0.125, -0.375), vec2f(0.375, -0.125), vec2f(-0.375, 0.125), vec2f(0.125, 0.375));

// The level of a mask sampled with up to fourfold anisotropy. A constant UV takes the full image.
fn coverage_level(x: vec2f, y: vec2f) -> f32 {
    let texels = vec2f(textureDimensions(albedo_texture));
    let sizes = vec2f(dot(x * texels, x * texels), dot(y * texels, y * texels));
    let area = max(min(sizes.x, sizes.y), max(sizes.x, sizes.y) / 16.0);
    return 0.5 * log2(max(1.0, area));
}

struct Held {
    @location(0) color: vec4f,
    @builtin(sample_mask) mask: u32,
}
