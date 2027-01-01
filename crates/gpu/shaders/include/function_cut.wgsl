//! pass=opaque blend=none cull=none depth=write shadow=cut
// What stands around a surface function that uses `look.cut`. Every picture of it asks the same function for its holes:
// the one of the camera, those of depth alone and the maps of sun and lamps. The render crate adds `Look`, `plain()` and
// `ae_time()`, which is 0 if the function never asks, so that the maps of lamps are kept.
#include "function_frame.wgsl"
#include "function_still.wgsl"
#include "function_holes.wgsl"

@vertex
fn vs_cut(in: VertexIn) -> Varyings {
    load_vertex(in);
    let linear = mat3_from4(MODEL_MATRIX);
    let own = VERTEX * vec3f(length(linear[0]), length(linear[1]), length(linear[2]));
    place_vertex();
    return Varyings(shadow_position(), DRAW, VERTEX, NORMAL, TANGENT, BINORMAL, UV, COLOR, INSTANCE_CUSTOM, own);
}

// A surface that does not move keeps its normal.
fn ae_turned(in: Varyings, normal: vec3f) -> vec3f {
    return normal;
}
