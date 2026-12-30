//! pass=screen
// One level of the nearest depth in each block of pixels, from the level above it. Zero is where nothing is.
@group(0) @binding(0) var source: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    return vec4f(f32(vertex & 1u) * 4.0 - 1.0, f32(vertex >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let size = vec2i(textureDimensions(source));
    // An odd row or column has no partner. Its neighbours take it along, so nothing at the edge is lost.
    let last = 1 + (size & vec2i(1));
    var nearest = 0.0;
    for (var y = 0; y <= last.y; y++) {
        for (var x = 0; x <= last.x; x++) {
            let texel = min(vec2i(at.xy) * 2 + vec2i(x, y), size - 1);
            nearest = max(nearest, textureLoad(source, texel, 0).r);
        }
    }
    return vec4f(nearest, 0.0, 0.0, 1.0);
}
