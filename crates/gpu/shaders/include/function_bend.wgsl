//! pass=transparent blend=mix cull=back depth=read reads=scene
// For a surface function that uses `look.bend` beside `look.alpha`, see `function_clear.wgsl`. It reads a copy of all
// that is solid.
#include "function_frame.wgsl"
#include "function_still.wgsl"
#include "function_through.wgsl"
#include "function_bent.wgsl"

// A surface that does not move keeps its normal.
fn ae_turned(in: Varyings, normal: vec3f) -> vec3f {
    return normal;
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    let look = surface(at);
    return ae_bent(ae_seen(at, look), look);
}
