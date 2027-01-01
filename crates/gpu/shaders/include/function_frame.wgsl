// What all shells of a surface function have.
#include "spatial.wgsl"
#include "soft.wgsl"
#include "floating_origin.wgsl"
#include "noise.wgsl"
#include "point.wgsl"

struct Material {
    unshaded: u32,
    normal_scale: f32,
    alone: u32,
    tint: vec4f,
    surface: vec4f,
    // In the order of the first line of the function.
    numbers: vec4f,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@group(1) @binding(1) var albedo_texture: texture_2d<f32>;
@group(1) @binding(2) var normal_texture: texture_2d<f32>;
@group(1) @binding(3) var metal_texture: texture_2d<f32>;

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = true;
const SHADOWS = true;

// 0 for what is no number or has no end. It looks at the exponent: a compiler with fast mathematics takes `x != x` out.
fn ae_finite(v: vec3f) -> vec3f {
    let exponent = bitcast<vec3u>(v) & vec3u(0x7f800000u);
    return select(v, vec3f(0.0), exponent == vec3u(0x7f800000u));
}

