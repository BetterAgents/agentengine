// For the shells that cut, move or let something through: `at` and the light of a pixel, as functions.
var<private> ae_light: vec3f;

// Through a hole one sees the inside of a thing. It has its light from there.
fn ae_point(in: Varyings, front: bool) -> Point {
#include "function_point.wgsl"
    at.time = ae_time();
    ae_light = light;
    NORMAL = ae_turned(in, NORMAL);
    if !front {
        NORMAL = -NORMAL;
    }
    at.normal = turn * normalize(NORMAL);
    FRONT_FACING = true;
    return at;
}
fn ae_surface(at: Point, look: Look) -> SurfaceLight {
    let m = materials[MATERIAL];
    var light = ae_light;
#include "function_look.wgsl"
    if m.unshaded != 0u {
        return unlit_surface();
    }
    return soft_surface(light);
}
fn ae_lit(at: Point, look: Look) -> vec4f {
    return surface_exit(ae_surface(at, look));
}
