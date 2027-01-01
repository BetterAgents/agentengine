//! pass=transparent blend=mix cull=back depth=read reads=scene
// For a surface function with `fn vertex` that also uses `look.bend`, see `function_bend.wgsl`.
#include "function_frame.wgsl"
#include "function_moved.wgsl"
#include "function_through.wgsl"
#include "function_bent.wgsl"

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    let placed = ae_placed(in);
    return shadow_position();
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    let look = surface(at);
    return ae_bent(ae_seen(at, look), look);
}
