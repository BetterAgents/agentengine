//! pass=opaque blend=none cull=back depth=write shadow=shared
// What stands around the surface function of a game: `soft.wgsl` with one call in it. The render crate puts the text of
// the game behind this one, and with it `Numbers` and `ae_numbers()`.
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

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    // Before any branch, as derivatives have to be.
    let pixel = max(length(dpdx(in.view_position)), length(dpdy(in.view_position)));
    let m = materials[MATERIAL];
    let texel = textureSample(albedo_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv);
    NORMAL = in.view_normal;
    TANGENT = in.view_tangent;
    BINORMAL = in.view_binormal;
    NORMAL_MAP = textureSample(normal_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv).rgb;
    ALBEDO = texel.rgb * in.mesh_color.rgb;
    METALLIC = in.custom.x;
    ROUGHNESS = in.custom.y;
    var light = vec3f(in.custom.zw, in.mesh_color.a);
    if m.alone != 0u {
        let worn = textureSample(metal_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv);
        ALBEDO *= m.tint.rgb;
        METALLIC = m.surface.x * worn.b;
        ROUGHNESS = m.surface.y * worn.g;
        light = vec3f(m.surface.zw, m.tint.a);
    }
    if m.unshaded == 0u && m.normal_scale > 0.0 {
        NORMAL_MAP_DEPTH = m.normal_scale;
        apply_normal_map();
    }

    let turn = mat3_from4(frame.inv_view);
    var at: Point;
    at.place = in_world(turn * in.view_position + frame.camera);
    at.own = in.own;
    at.uv = in.mesh_uv;
    at.normal = turn * normalize(NORMAL);
    at.eye = turn * VIEW;
    at.color = ALBEDO;
    at.metallic = METALLIC;
    at.roughness = ROUGHNESS;
    at.light = light;
    at.pixel = pixel;
    at.my = ae_numbers(m.numbers);
    at.time = frame.time;
    let look = surface(at);
    ALBEDO = saturate(ae_finite(look.color));
    let metal_rough = saturate(ae_finite(vec3f(look.metallic, look.roughness, 0.0)));
    METALLIC = metal_rough.x;
    ROUGHNESS = metal_rough.y;
    light = clamp(ae_finite(look.light), vec3f(0.0), vec3f(100.0));
    // A normal that was left alone keeps its bits. One of any length counts, but not one without a direction.
    let normal = ae_finite(look.normal);
    let longest = max(abs(normal.x), max(abs(normal.y), abs(normal.z)));
    if any(normal != at.normal) && longest > 1e-12 {
        NORMAL = normalize(mat3_from4(frame.view) * (normal / longest));
    }
    if m.unshaded != 0u {
        return unlit();
    }
    return soft_lit(light);
}
