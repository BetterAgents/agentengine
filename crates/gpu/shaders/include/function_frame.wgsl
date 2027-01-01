// What all shells of a surface function have: the material, and the way from a mesh to the pixel.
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

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) view_normal: vec3f,
    @location(3) view_tangent: vec3f,
    @location(4) view_binormal: vec3f,
    @location(5) mesh_uv: vec2f,
    @location(6) mesh_color: vec4f,
    @location(7) @interpolate(flat) custom: vec4f,
    @location(8) own: vec3f,
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    load_vertex(in);
    let linear = mat3_from4(MODEL_MATRIX);
    let own = VERTEX * vec3f(length(linear[0]), length(linear[1]), length(linear[2]));
    place_vertex();
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, TANGENT, BINORMAL, UV, COLOR, INSTANCE_CUSTOM, own);
}

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    load_vertex(in);
    place_vertex();
    return shadow_position();
}

// 0 for what is no number or has no end. It looks at the exponent: a compiler with fast mathematics takes `x != x` out.
fn ae_finite(v: vec3f) -> vec3f {
    let exponent = bitcast<vec3u>(v) & vec3u(0x7f800000u);
    return select(v, vec3f(0.0), exponent == vec3u(0x7f800000u));
}

