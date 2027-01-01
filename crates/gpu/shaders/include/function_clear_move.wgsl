//! pass=transparent blend=mix cull=back depth=read
// For a surface function with `fn vertex` that also uses `look.alpha`, see `function_clear.wgsl`.
#include "function_frame.wgsl"
#include "function_moved.wgsl"
#include "function_through.wgsl"

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    let placed = ae_placed(in);
    return shadow_position();
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    return surface_exit(ae_seen(at, surface(at)));
}
