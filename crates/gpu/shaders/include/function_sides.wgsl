// For the shells that draw both sides of a surface: `at` and the light of a pixel, as functions.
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
fn ae_lit(at: Point, look: Look) -> vec4f {
    let m = materials[MATERIAL];
    var light = ae_light;
#include "function_look.wgsl"
}
