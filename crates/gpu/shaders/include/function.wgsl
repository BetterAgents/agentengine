//! pass=opaque blend=none cull=back depth=write shadow=shared
// What stands around the surface function of a game: `soft.wgsl` with one call in it. The render crate puts the text of
// the game behind this one, and with it `Numbers` and `ae_numbers()`. One that cuts or
// moves gets `function_cut.wgsl`, `function_move.wgsl` or `function_move_cut.wgsl`.
#include "function_frame.wgsl"
#include "function_still.wgsl"
#include "look.wgsl"

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
#include "function_point.wgsl"
    at.time = frame.time;
    let look = surface(at);
#include "function_look.wgsl"
    if m.unshaded != 0u {
        return unlit();
    }
    return soft_lit(light);
}
