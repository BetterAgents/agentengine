//! pass=screen
#include "include/shutter.wgsl"

@group(0) @binding(2) var depths: texture_depth_multisampled_2d;

// The nearest surface and how much of this pixel it covers.
fn nearest(at: vec2i) -> vec2f {
    var d = 0.0;
    var covered = 0.0;
    let samples = textureNumSamples(depths);
    for (var i = 0u; i < samples; i++) {
        let here = textureLoad(depths, at, i);
        covered = select(covered, 0.0, here > d * 1.05) + f32(here * 1.05 >= d);
        d = max(d, here);
    }
    return vec2f(d, covered / f32(samples));
}
