//! pass=opaque blend=none cull=none depth=write shadow=cut
// For a surface function with `fn vertex` that also uses `look.cut`, see `function_cut.wgsl`.
#include "function_frame.wgsl"
#include "function_moved.wgsl"
#include "function_holes.wgsl"

@vertex
fn vs_cut(in: VertexIn) -> Varyings {
    var placed = ae_placed(in);
    placed.clip = shadow_position();
    return placed;
}
