//! pass=opaque blend=none cull=none depth=write shadow=own
//! define=CUT_AWAY alpha_cut
// Seeded trees and bushes. The second UV holds the openness of the crown (-1 for wood)
// and how far up its twig the leaf sits. The two passes bend and cut out the same leaves.
#include "include/spatial.wgsl"
#include "include/soft.wgsl"
#include "include/land.wgsl"
#include "include/coverage.wgsl"

override CUT_AWAY: bool = false;
struct Material {
    eye: vec3f,
    distance: f32,
    wind: vec4f,
    cover: vec4f,
    through: f32,
    faceted: u32,
    alpha_cut: f32,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@group(1) @binding(1) var albedo_texture: texture_2d<f32>;
// Brightness, two slopes and the lichen on the bark.
@group(1) @binding(2) var heights: texture_2d<f32>;

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = true;
const SHADOWS = true;

fn grow(in: VertexIn) {
    load_vertex(in);
    let m = materials[MATERIAL];
    let root = MODEL_MATRIX[3].xyz + frame.origin;
    // A buttress or a low stem stays in the ground on the downhill side too. Fade the
    // shear into the trunk. The direction of the main stem is still the one of the instance.
    if VERTEX.y < 0.79 {
        let slope = INSTANCE_CUSTOM.zw;
        let lift = dot(slope, VERTEX.xz);
        // Tuck uphill roots into the bank. The downhill ones reach the full slope.
        let low = (1.0 - smoothstep(0.12, 0.79, VERTEX.y)) * select(1.0, 0.69, lift > 0.0);
        VERTEX.y += low * clamp(lift, -0.86, 0.86);
        NORMAL -= low * NORMAL.y * vec3f(slope.x, 0.0, slope.y);
    }
    var shown = 1.0;
    if m.distance > 0.0 {
        shown = 1.0 - smoothstep(m.distance * 0.85, m.distance, distance(root, m.eye));
    }
    let sway = m.wind.w * in.color.a * smoothstep(0.0, 0.24, VERTEX.y);
    VERTEX *= shown;
    place_vertex();
    if sway <= 0.0 || dot(m.wind.xy, m.wind.xy) == 0.0 {
        return;
    }
    let push = blown(root.xz, vec4f(m.wind.xyz, frame.time), INSTANCE_CUSTOM.x);
    let bend = push * sway;
    let lean = bend * min(1.0, 0.47 / max(length(bend), 1e-6));
    let phase = frame.time * 5.3 + INSTANCE_CUSTOM.x * 6.28 + dot(in.position, vec3f(4.1, 2.7, -3.5));
    let flutter = sin(phase) * min(1.0, length(m.wind.xy) * sway) * 0.081 * UV2.y;
    let delta = vec3f(lean.x, flutter - 0.22 * dot(lean, lean), lean.y);
    VERTEX += mat3_from4(frame.view) * delta * (INSTANCE_CUSTOM.y * shown);
}

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) view_normal: vec3f,
    @location(3) uv: vec2f,
    @location(4) pigment: vec4f,
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    grow(in);
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, UV, vec4f(COLOR.rgb, UV2.x));
}

struct Holes {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec3f,
}

@vertex
fn vs_cut(in: VertexIn) -> Holes {
    grow(in);
    return Holes(shadow_position(), vec3f(UV, UV2.x));
}

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    grow(in);
    return shadow_position();
}

// A distant leaf covers only a fraction of the pixel. Count more of it as the footprint grows.
fn threshold(level: f32) -> f32 {
    return materials[MATERIAL].alpha_cut / (1.0 + 0.24 * level);
}

@fragment
fn fs_cut(in: Holes) {
    let level = coverage_level(dpdx(in.uv.xy), dpdy(in.uv.xy));
    if in.uv.z > -0.5 {
        let alpha = textureSampleLevel(albedo_texture, linear_mipmap_repeat, in.uv.xy, level).a;
        if alpha < threshold(level) {
            discard;
        }
    }
}

fn plant(in: Varyings, front: bool, sample: bool) -> vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let leaf = in.pigment.a > -0.5;
    let x = dpdx(in.uv);
    let y = dpdy(in.uv);
    let dx = dpdx(in.view_position);
    let dy = dpdy(in.view_position);
    let face = normalize(cross(dy, dx));
    var relief: vec4f;
    if leaf {
        relief = textureSampleGrad(albedo_texture, linear_mipmap_anisotropic_repeat, in.uv, x, y);
        if CUT_AWAY && !sample && relief.a < threshold(coverage_level(x, y)) {
            discard;
        }
    } else {
        relief = textureSampleGrad(heights, linear_mipmap_anisotropic_repeat, in.uv, x, y);
    }

    // The texture follows a bend in a branch, and the folds of a leaf follow the card's tilt.
    let side = unit_or_zero(dx * y.y - dy * x.y);
    let along = unit_or_zero(dy * x.x - dx * y.x);
    let slope = (relief.gb * 2.0 - 1.0) * sign(x.x * y.y - x.y * y.x);
    let bump = side * slope.x + along * slope.y;
    NORMAL = normalize(in.view_normal + bump * 0.95 + select(vec3f(0.0), face * 0.23, leaf));
    if m.faceted != 0u {
        NORMAL = face;
    }
    ALBEDO = in.pigment.rgb * (relief.r * 1.54);
    if leaf {
        // The young leaves are warmer than the older, more heavily pigmented growth.
        let young = smoothstep(0.54, 0.78, relief.r);
        ALBEDO *= mix(vec3f(0.82, 0.96, 1.08), vec3f(1.08, 1.0, 0.89), young);
    } else {
        ALBEDO = mix(ALBEDO, vec3f(0.45, 0.48, 0.35), relief.a * 0.77);
    }
    let up = dot(NORMAL, frame.view[1].xyz);
    let edge = 1.0 - m.cover.a;
    ALBEDO = sound_color(mix(ALBEDO, m.cover.rgb, smoothstep(edge - 0.12, edge + 0.12, up) * step(0.001, m.cover.a)));
    ROUGHNESS = select(0.94, 0.71, leaf);
    SPECULAR = select(0.2, 0.28, leaf);
    FRONT_FACING = true;
    if leaf {
        let open = saturate(in.pigment.a);
        AO = mix(0.49, 1.0, open);
        if m.through > 0.0 {
            // Use the sunward face for the shadow lookup, even when the sun is behind the leaf.
            FRONT_FACING = dot(NORMAL, frame.fill) >= 0.0;
            BACKLIGHT = vec3f(1.06, 1.0, 0.62) * m.through * mix(0.59, 1.0, open);
        }
    }
    let surface = soft_surface(vec3f(0.0));
    FRONT_FACING = front;
    return surface_exit(surface);
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return plant(in, front, false);
}

// With four samples keep thin leaves as partial coverage. Use one common mip level for the
// four edges. The colour and the relief above still use anisotropic filtering.
@fragment
fn fs_held(in: Varyings, @builtin(front_facing) front: bool) -> Held {
    let x = dpdx(in.uv);
    let y = dpdy(in.uv);
    let level = coverage_level(x, y);
    var mask = 15u;
    if CUT_AWAY && in.pigment.a > -0.5 {
        mask = 0u;
        let distant = smoothstep(1.0, 3.0, level);
        for (var i = 0u; i < 4u; i++) {
            let uv = in.uv + x * SAMPLES[i].x + y * SAMPLES[i].y;
            let alpha = textureSampleLevel(albedo_texture, linear_mipmap_repeat, uv, level - 1.0).a;
            let area = (f32(i) + 0.5) * mix(0.25, 0.19, smoothstep(3.0, 6.0, level));
            let cutoff = mix(materials[MATERIAL].alpha_cut, area, distant);
            mask |= select(0u, 1u << i, alpha >= cutoff);
        }
        if mask == 0u {
            discard;
        }
    }
    return Held(plant(in, front, true), mask);
}
