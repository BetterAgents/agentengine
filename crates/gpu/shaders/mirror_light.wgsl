//! pass=compute
// Light on the walls of a room, in linear space. Only the first pass uses
// shadow maps. A change in strength or colour begins at light.
#include "include/std.wgsl"
#include "include/probes.wgsl"

struct Source {
    at: vec3f,
    // Zero for the sun and the fill light.
    inverse: f32,
    to: vec3f,
    attenuation: f32,
    color: vec3f,
    specular: f32,
    cone: f32,
    power: f32,
    // Coefficients of reverse depth for lamps, first row and size for suns.
    depth: vec2f,
    // Sun projection in texels, or the first row and face size of a lamp.
    map: mat4x4f,
}
struct Job {
    eye: vec3f,
    side: u32,
    ambient: vec3f,
    count: u32,
    along: mat3x4f,
    sources: array<Source, 32>,
}
@group(0) @binding(0) var<uniform> job: Job;
// Three words per texel. The low 24 bits have colour, normal with roughness,
// and emission. The high bytes have metal and the two halves of signed depth.
@group(0) @binding(1) var<storage, read> walls: array<u32>;
@group(0) @binding(2) var<storage, read_write> masks: array<u32>;
@group(0) @binding(3) var atlas: texture_depth_2d;
@group(0) @binding(4) var level: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(5) var linear_clamp: sampler;
@group(0) @binding(6) var nearest_clamp: sampler;
@group(0) @binding(7) var finer: texture_cube<f32>;

fn cube_direction(p: vec2f, face: u32) -> vec3f {
    switch face {
        case 0u: { return vec3f(1.0, -p.y, -p.x); }
        case 1u: { return vec3f(-1.0, -p.y, p.x); }
        case 2u: { return vec3f(p.x, 1.0, p.y); }
        case 3u: { return vec3f(p.x, -1.0, -p.y); }
        case 4u: { return vec3f(p.x, -p.y, 1.0); }
        default: { return vec3f(-p.x, -p.y, -1.0); }
    }
}

struct Hit {
    point: vec3f,
    depth: f32,
    normal: vec3f,
    rough: f32,
    color: vec3f,
    metal: f32,
    glow: vec3f,
}

fn hit(id: vec3u, i: u32) -> Hit {
    let c = walls[i * 3u];
    let n = walls[i * 3u + 1u];
    let e = walls[i * 3u + 2u];
    let depth = unpack2x16float((n >> 24u) | ((e >> 24u) << 8u)).x;
    let point = cube_direction((vec2f(id.xy) + 0.5) * (2.0 / f32(job.side)) - 1.0, id.z) * depth;
    let oct = unpack4x8unorm(n);
    let xy = oct.xy * 2.0 - 1.0;
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    let fold = max(-z, 0.0);
    let normal = normalize(vec3f(xy - select(vec2f(-fold), vec2f(fold), xy >= vec2f(0.0)), z));
    let albedo = unpack4x8unorm(c);
    let glow = vec3f(vec3u(e, e >> 6u, e >> 12u) & vec3u(63u)) * exp2(f32((e >> 18u) & 63u) - 32.0);
    return Hit(point, depth, normal, oct.z, albedo.rgb * albedo.rgb, albedo.a, glow);
}

// Shadow depth increases towards the light. Lift the point by at most one
// texel, including the rounding of the stored half depth.
fn reaches(s: Source, h: Hit) -> bool {
    if s.inverse == 0.0 {
        if dot(h.normal, s.to) <= 0.0 {
            return false;
        }
        let lift = 1.0 / length(vec3f(s.map[0].x, s.map[1].x, s.map[2].x));
        let at = (s.map * vec4f(h.point + h.normal * lift, 1.0)).xyz;
        // Through a window the eye can see beyond the map. Never read a neighbour's tile.
        let tile = at.xy - vec2f(0.0, s.depth.x);
        if any(tile < vec2f(0.0)) || any(tile >= vec2f(s.depth.y)) {
            return false;
        }
        return at.z + 0.00003 >= textureLoad(atlas, vec2i(at.xy), 0);
    }
    let ray = h.point - s.at;
    let distance = length(ray);
    if distance * s.inverse >= 1.0 || dot(h.normal, ray) >= 0.0 || dot(ray, s.to) < s.cone * distance {
        return false;
    }
    let tile = s.map[0].y;
    let through = probe_way(ray + h.normal * min(2.0 * distance / tile, 0.1));
    let corner = vec2f(f32(through.face) * tile, s.map[0].x);
    let at = corner + clamp((through.at * 0.5 + 0.5) * tile, vec2f(0.5), vec2f(tile - 0.5));
    let own = s.depth.x + s.depth.y / through.far;
    return own + 1.0 / 65535.0 >= textureLoad(atlas, vec2i(at), 0);
}

@compute @workgroup_size(8, 8)
fn mask(@builtin(global_invocation_id) id: vec3u) {
    let i = (id.z * job.side + id.y) * job.side + id.x;
    let h = hit(id, i);
    var bits = 0u;
    if h.depth > 0.0 {
        for (var j = 0u; j < job.count; j++) {
            if reaches(job.sources[j], h) {
                bits |= 1u << j;
            }
        }
    }
    masks[i] = bits;
}

// One bounce. Direct highlights use the captured metal and roughness. For a
// polished surface in the cube itself the probes stand in for another mirror.
fn lit(h: Hit, visible: u32) -> vec3f {
    let view = -normalize(h.point);
    let body = h.color * (1.0 - h.metal);
    let f0 = mix(vec3f(0.04), h.color, h.metal);
    var around = max(job.ambient + (job.along * h.normal).rgb, vec3f(0.0));
    var reflected = around;
    if probes.grids != 0u {
        let at = job.eye + h.point + h.normal * PROBE_LIFT + view * PROBE_PULL;
        let sum = probe_light(at, h.normal, reflect(-view, h.normal), probes.grids == 1u);
        let part = select(1.0, sum.sure, probes.local_only != 0u);
        around = mix(around, sum.around * sum.around, part);
        reflected = mix(reflected, sum.mirrored * sum.mirrored, part);
    }
    var result = h.glow + body * around + reflected * h.color * h.metal * (1.0 - 0.5 * h.rough);
    let alpha = max(h.rough * h.rough, 0.01);
    let facing = max(dot(h.normal, view), 0.001);
    var left = visible;
    while left != 0u {
        let s = job.sources[firstTrailingBit(left)];
        left &= left - 1u;
        var to = s.to;
        var strength = 1.0;
        if s.inverse != 0.0 {
            let ray = s.at - h.point;
            let distance = max(length(ray), 0.0001);
            to = ray / distance;
            let near = distance * s.inverse;
            let fade = max(1.0 - near * near * near * near, 0.0);
            strength = fade * fade * pow(distance, -s.attenuation);
            if s.cone > -1.5 {
                let rim = (1.0 - dot(-to, s.to)) / max(1.0 - s.cone, 1e-6);
                strength *= 1.0 - pow(clamp(rim, 0.0001, 1.0), s.power);
            }
        }
        let slope = saturate(dot(h.normal, to));
        let halfway = (to + view) / max(length(to + view), 1e-6);
        let cosine = saturate(dot(h.normal, halfway));
        let k = alpha / (1.0 - cosine * cosine + cosine * cosine * alpha * alpha);
        let hidden = 0.5 / max(mix(2.0 * slope * facing, slope + facing, alpha), 0.001);
        let specular = f0 * min(k * k * hidden * s.specular, 64.0);
        result += s.color * (body + specular) * (strength * slope);
    }
    return min(result, vec3f(65504.0));
}

@compute @workgroup_size(8, 8)
fn light(@builtin(global_invocation_id) id: vec3u) {
    let i = (id.z * job.side + id.y) * job.side + id.x;
    let h = hit(id, i);
    var value = vec4f(0.0);
    if h.depth > 0.0 {
        value = vec4f(lit(h, masks[i]), 1.0);
    } else if h.depth < 0.0 {
        value.a = 1.0;
    }
    textureStore(level, id.xy, id.z, value);
}

// Filter directions on the cube. Samples straddling two faces take light from
// both, including the alpha that tells the surface how much sky to keep.
@compute @workgroup_size(8, 8)
fn blur(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(level).x;
    if max(id.x, id.y) >= size {
        return;
    }
    let p = (vec2f(id.xy) + 0.5) * (2.0 / f32(size)) - 1.0;
    let ray = normalize(cube_direction(p, id.z));
    let up = select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 0.0, 1.0), abs(ray.z) < 0.999);
    let right = normalize(cross(up, ray));
    let above = cross(ray, right);
    let spread = 2.0 / f32(size);
    var sum = vec4f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let way = ray + (right * f32(x) + above * f32(y)) * spread;
            let weight = select(1.0, 2.0, x == 0) * select(1.0, 2.0, y == 0);
            sum += textureSampleLevel(finer, linear_clamp, way, 0.0) * weight;
        }
    }
    textureStore(level, id.xy, id.z, sum / 16.0);
}
