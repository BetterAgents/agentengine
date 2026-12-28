//! pass=transparent blend=mix cull=none depth=read reads=scene
// The falling sheet, its loose strands and spray have the same clock and use a single draw.
#include "include/spatial.wgsl"
#include "include/soft.wgsl"
#include "include/floating_origin.wgsl"
#include "include/noise.wgsl"

struct Material {
    waves: array<vec4f,5>,
    heights: array<vec4f,2>,
    extent: vec2f,
    round: u32,
    cell: f32,
    color: vec4f,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@group(1) @binding(1) var ripple_texture: texture_2d<f32>;
#include "include/water_height.wgsl"

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = true;
const SHADOWS = true;

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) normal: vec3f,
    @location(3) uv: vec2f,
    // Sheet, loose strands, mist, droplets. Then progress, flow and random phase.
    @location(4) part: vec4f,
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    load_vertex(in);
    let kind = UV2.x;
    var age = UV2.y;
    var amount = COLOR.r;
    if kind < 1.5 {
        let released = UV.y - frame.time;
        let loose = smoothstep(0.0, 0.73, age);
        let p = vec2f(UV.x * 7.0, released * 5.8) + kind * 17.3;
        let wave = hills2(p, 256) - 0.5;
        let gust = hills2(p * vec2f(0.3, 0.42), 256) - 0.5;
        // Keep the lip attached to the upper waves. Further down, vary the speed and thickness.
        let here = (MODEL_MATRIX * vec4f(VERTEX, 1.0)).xyz;
        let spacing = max(materials[MATERIAL].cell, distance(here.xz, frame.camera.xz) / 16.0);
        let pinned = 1.0 - smoothstep(0.0, 0.43, age);
        // The upper grid joins wave samples with straight triangles. Give the rolling edge enough
        // thickness to cover their chords, even when the two grids have different spacing.
        let heights = materials[MATERIAL].heights;
        let overlap = min(0.036, 0.003 + 0.54 * (dot(heights[0], vec4f(1.0)) + heights[1].x));
        VERTEX.y += (water_height(here, spacing) + overlap) * pinned;
        amount *= smoothstep(-1.0, 0.0, age);
        VERTEX.z += (wave * 0.126 + gust * 0.17) * loose;
        VERTEX.x += (wave * 0.043 - gust * 0.098) * loose;
        place_vertex();
    } else {
        // A mist puff, a drop kicked up from the plunge, or a bead shed on the way down.
        var velocity = vec3f(0.0);
        if kind > 3.5 {
            let lifetime = sqrt(max(-VERTEX.y, 0.01) / 4.905);
            age = fract(frame.time / lifetime + UV2.y);
            let t = age * lifetime;
            let separate = 0.24 + 0.36 * COLOR.r;
            let drift = max(0.0, age - separate);
            let crosswind = (COLOR.g - 0.5) * 1.17;
            let forward = VERTEX.z / lifetime + 0.31 * COLOR.r;
            VERTEX = vec3f(VERTEX.x + crosswind * drift * lifetime, -4.905 * t * t, forward * t);
            velocity = vec3f(crosswind, -9.81 * t, forward);
            amount = COLOR.a * smoothstep(separate, separate + 0.13, age) * (1.0 - smoothstep(0.94, 1.0, age));
        } else {
            let spray = kind > 2.5;
            let lifetime = select(0.66 + 0.47 * COLOR.g, 0.14 + 0.41 * COLOR.g, spray);
            age = fract(frame.time / lifetime + UV2.y);
            let t = age * lifetime;
            let rise = select(0.12 + COLOR.r * COLOR.r * 0.64, 4.905 * lifetime, spray);
            velocity = vec3f(COLOR.b * 1.8 - 0.9, rise, 0.08 + 0.96 * COLOR.r);
            VERTEX += velocity * t;
            if spray {
                VERTEX.y -= 4.905 * t * t;
                velocity.y -= 9.81 * t;
            }
            amount = COLOR.a * smoothstep(0.0, 0.13, age) * (1.0 - smoothstep(0.43, 1.0, age));
        }
        place_vertex();
        if kind > 2.5 {
            let axis = (mat3_from4(MODELVIEW_MATRIX) * velocity).xy;
            let tangent = axis / max(0.001, length(axis));
            let radius = 0.002 + 0.006 * COLOR.b;
            let trail = min(0.023, length(axis) * 0.0033);
            let offset = tangent * UV.y * (radius + trail) + vec2f(-tangent.y, tangent.x) * UV.x * radius;
            VERTEX += vec3f(offset, 0.0);
        } else {
            let radius = (0.13 + 0.26 * COLOR.b) * (0.66 + age);
            VERTEX += vec3f(UV * vec2f(radius, radius * 0.84), 0.0);
        }
    }
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, UV, vec4f(kind, age, amount, COLOR.b));
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let kind = in.part.x;
    let age = in.part.y;
    let amount = in.part.z;
    let time = frame.time;
    let released = vec2f(in.uv.x + kind * 3.1, in.uv.y - time);
    let swell = textureSample(ripple_texture, linear_mipmap_anisotropic_repeat, released * vec2f(0.42, 0.61));
    let strand = released + vec2f(0.063 * swell.z, 0.034 * swell.x);
    // U in metres, V in seconds. Long threads keep their neighbours. Finer beads outrun them.
    let first = textureSample(ripple_texture, linear_mipmap_anisotropic_repeat, strand * vec2f(1.07, 0.93));
    let second = textureSample(ripple_texture, linear_mipmap_anisotropic_repeat,
        strand * vec2f(2.74, 1.72) + first.xy * 0.017 + vec2f(0.0, time * 0.031));
    let bead = textureSample(ripple_texture, linear_mipmap_anisotropic_repeat, strand * vec2f(5.8, 3.76) + second.xy * 0.019);
    let froth = 0.49 * first.z + 0.36 * second.z + 0.33 * bead.z + 0.30 * swell.z;
    var foam = 1.0;
    var opacity = 0.0;
    if kind < 1.5 {
        let loose = smoothstep(0.02, 0.65, age);
        let curl = first.xy + 0.53 * second.xy + 0.36 * bead.xy;
        let axis = mat3_from4(frame.view) * MODEL_MATRIX[0].xyz;
        let rings = normalize(cross(in.normal, axis));
        let normal = normalize(in.normal + 0.88 * axis * curl.x + 0.43 * rings * curl.y);
        NORMAL = select(-normal, normal, dot(normal, VIEW) >= 0.0);
        let aeration = smoothstep(-0.26, 0.33, froth + 0.17 * curl.x);
        let breaker = hills2(vec2f(in.uv.x * 3.45, 43.0 + kind * 9.5 + released.y * 0.73), 256);
        let lace = 0.57 * aeration + 0.43 * breaker + 0.12 * loose * bead.z;
        let tear = smoothstep(0.38, 0.80, age + 0.17 * swell.x - 0.10 * swell.z);
        let thread = smoothstep(0.22, 0.60, lace + 0.22 * second.x + tear * bead.z * 0.29);
        let broken = smoothstep(0.54, 0.76, lace + 0.28 * first.x + 0.16 * bead.x);
        let gaps = smoothstep(-0.47, 0.20, swell.z + 0.46 * first.z + 0.38 * bead.x);
        foam = saturate(0.08 + 0.61 * lace + 0.17 * loose + 0.17 * tear + 0.26 * bead.z);
        opacity = amount * mix(0.99, thread * (0.72 + 0.25 * foam) * mix(0.18, 1.0, gaps), tear);
        if kind > 0.5 {
            opacity = amount * loose * broken * 0.91;
        }
    } else {
        NORMAL = normalize(VIEW + frame.view[1].xyz * 1.4);
        let radius = length(in.uv);
        let cloud = smoothstep(-0.55, 0.55, froth + 0.54 - radius);
        opacity = amount * 0.088 * cloud * (1.0 - smoothstep(0.45, 1.0, radius));
        if kind > 2.5 {
            opacity = 0.68 * amount * (1.0 - smoothstep(0.48, 1.0, radius));
        }
    }
    // Front and back of an aerated film both catch the sun.
    FRONT_FACING = dot(NORMAL, frame.fill) >= 0.0;
    BACKLIGHT = vec3f(0.19) * foam;
    let grey = dot(m.color.rgb, vec3f(0.213, 0.715, 0.072));
    let clear = mix(m.color.rgb, vec3f(grey), 0.52) * vec3f(0.53, 0.56, 0.61);
    ALBEDO = mix(clear, vec3f(0.82, 0.88, 0.9), foam * (0.77 + 0.23 * foam));
    SPECULAR = 0.36;
    ROUGHNESS = mix(0.15, 0.64, foam);
    var out = soft_surface(vec3f(0.0));
    // A clear patch bends the light of the bed. Transparent layers stay visible through the film.
    if kind < 1.5 {
        let bent = SCREEN_UV - vec2f(first.x, first.y) * 0.03 / max(-VERTEX.z, 1.0);
        if all(saturate(bent) == bent) && scene_depth(bent).r < FRAGCOORD.z {
            out.color = mix(out.color, scene_light(bent), 0.21 * (1.0 - foam) * smoothstep(0.31, 0.69, age));
        }
    }
    out.alpha = saturate(opacity);
    return surface_exit(out);
}
