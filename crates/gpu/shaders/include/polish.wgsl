#include "arrive.wgsl"

override POLISH: bool = false;

// Beside the blurred scene and its depth, only for the second drawing of a solid.
@group(3) @binding(2) var ray_mirror: texture_2d<f32>;

// Both the point and the reflected direction are in view space.
fn arrive_screen(point: vec3f, way: vec3f, roughness: f32) -> Arrived {
    return Arrived(vec3f(0.0), 0.0);
}
