//! pass=opaque blend=none cull=back depth=write shadow=own
struct Material {
#include "include/foliage_fields.wgsl"
    waterline: vec2f,
    water_area: vec4f,
}
#include "include/foliage.wgsl"
#include "include/soak.wgsl"

fn ground_finish() {
    soak(materials[MATERIAL].waterline, materials[MATERIAL].water_area);
}
