//! pass=transparent blend=none cull=none depth=write reads=scene
const CONTACT = true;
@group(1) @binding(3) var obstacles: texture_2d<f32>;

// Horizontal change in velocity, foam at a solid and foam from a fall.
// A sheet with no cuts and no falls has the built-in single black texel.
fn interaction(uv: vec2f) -> vec4f {
    if textureDimensions(obstacles).x <= 1u {
        return vec4f(0.0);
    }
    return textureSampleLevel(obstacles, linear_clamp, uv, 0.0);
}
#include "include/water_surface.wgsl"
