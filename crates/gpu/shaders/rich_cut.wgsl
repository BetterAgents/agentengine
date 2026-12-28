//! pass=opaque blend=none cull=none depth=write shadow=own zero=waterline,water_area
//! define=CUT_AWAY alpha_cut
// Leaves, grass and fences: a surface with holes that is seen from both sides, see `include/rich.wgsl`.
#include "include/cut.wgsl"

fn blow(paint: f32) {}
