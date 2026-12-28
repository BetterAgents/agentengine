//! pass=screen
#include "include/shutter.wgsl"

@group(0) @binding(2) var depths: texture_depth_2d;
fn nearest(at: vec2i) -> vec2f {
    return vec2f(textureLoad(depths, at, 0), 1.0);
}
