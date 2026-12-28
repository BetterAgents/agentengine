//! pass=opaque blend=none cull=none depth=write shadow=own zero=waterline,water_area
//! define=CUT_AWAY alpha_cut
// The same, but the wind moves it.
#include "include/cut.wgsl"

fn blow(paint: f32) {
    sway(paint);
}
