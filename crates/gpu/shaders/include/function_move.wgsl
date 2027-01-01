//! pass=opaque blend=none cull=none depth=write shadow=own
// For a surface function with `fn vertex`. Each map of the sun and of lamps moves the points too.
#include "function_frame.wgsl"
#include "function_moved.wgsl"
#include "function_sides.wgsl"

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    let placed = ae_placed(in);
    return shadow_position();
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    return ae_lit(at, surface(at));
}
