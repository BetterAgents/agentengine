//! pass=transparent blend=none cull=none depth=write reads=scene
// The ordinary shader and its recordings have no obstacle binding.
const CONTACT = false;
fn interaction(place: vec2f) -> vec4f {
    return vec4f(0.0);
}
#include "include/water_surface.wgsl"
