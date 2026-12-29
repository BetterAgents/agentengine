override COVER: bool = false;

@group(2) @binding(15) var cover_tile: texture_2d<f32>;

// Sunlight that reaches a point in view space through both cloud layers.
fn cover_through(point: vec3f) -> f32 {
    return 1.0;
}
