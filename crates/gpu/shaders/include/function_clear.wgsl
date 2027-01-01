//! pass=transparent blend=mix cull=back depth=read
// What stands around a surface function that uses `look.alpha`. Like glass it is drawn after all that is solid, sorted
// with other glass, water and particles, and has no shadow.
#include "function_frame.wgsl"
#include "function_still.wgsl"
#include "function_through.wgsl"

// A surface that does not move keeps its normal.
fn ae_turned(in: Varyings, normal: vec3f) -> vec3f {
    return normal;
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    return surface_exit(ae_seen(at, surface(at)));
}
