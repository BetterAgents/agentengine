// A wet band on an opaque glTF surface keeps the file's maps and both sets of UVs.
struct Material {
#include "model_fields.wgsl"
    waterline: vec2f,
    water_area: vec4f,
}
#include "model_surface.wgsl"
#include "soft.wgsl"
#include "soak.wgsl"

const BLENDED = false;

fn shine() -> vec4f {
    soak(materials[MATERIAL].waterline, materials[MATERIAL].water_area);
    return soft_lit(own_light());
}
