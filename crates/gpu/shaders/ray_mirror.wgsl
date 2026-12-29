#include "include/trace_scene.wgsl"
#include "include/std.wgsl"
#include "include/probes.wgsl"

// All points and directions after leaving the mirror are in scene axes. Add the
// floating origin only for the probe grids, which use absolute world positions.
struct MirrorLamp {
    position: vec3f,
    inv_radius: f32,
    color: vec3f,
    attenuation: f32,
    direction: vec3f,
    specular: f32,
    cone: f32,
    cone_attenuation: f32,
    pad: vec2f,
}

struct MirrorView {
    inv_view: mat4x4f,
    clip: mat4x4f,
    origin: vec3f,
    far: f32,
    ambient: vec3f,
    lamp_count: u32,
    sun: vec3f,
    sun_specular: f32,
    sun_color: vec3f,
    pad: f32,
    fill: vec3f,
    fill_specular: f32,
    fill_color: vec3f,
    inspect: u32,
    lamps: array<MirrorLamp, 8>,
}

@group(1) @binding(0) var<uniform> camera: MirrorView;
@group(1) @binding(1) var requests: texture_2d<f32>;
@group(1) @binding(2) var answer: texture_storage_2d<rgba16float, write>;
@group(1) @binding(3) var request_samples: texture_multisampled_2d<f32>;
@group(2) @binding(0) var nearest_clamp: sampler;
@group(2) @binding(1) var linear_clamp: sampler;

// As in add_light, with Lambert diffuse and a finite highlight even at zero roughness.
fn direct(hit: RayHit, eye: vec3f, to: vec3f, strength: f32) -> vec3f {
    let n = hit.normal;
    let light = saturate(dot(n, to));
    if light <= 0.0 {
        return vec3f(0.0);
    }
    let h = normalize(eye + to);
    let half_cos = saturate(dot(n, h));
    let alpha = max(0.0036, hit.roughness * hit.roughness);
    let a = half_cos * alpha;
    let k = alpha / (1.0 - half_cos * half_cos + a * a);
    let visible = max(1e-4, dot(n, eye));
    let hidden = 0.5 / mix(2.0 * light * visible, light + visible, alpha);
    let f0 = mix(vec3f(0.04), hit.color, hit.metallic);
    let edge = 1.0 - saturate(dot(to, h));
    let fresnel = mix(f0, vec3f(1.0), edge * edge * edge * edge * edge);
    let shine = min(vec3f(16.0), fresnel * (light * strength * hidden * k * k));
    return hit.color * ((1.0 - hit.metallic) * light) + shine;
}

fn incident(hit: RayHit, point: vec3f, eye: vec3f) -> vec3f {
    // The scene encodes an unlit material by putting its colour in both fields.
    if all(hit.color == hit.glow) {
        return hit.glow;
    }
    let normal = hit.normal;
    var around = camera.ambient;
    var mirrored = around;
    if probes.grids != 0u {
        let place = point + camera.origin + normal * PROBE_LIFT + eye * PROBE_PULL;
        let light = probe_light(place, normal, reflect(-eye, normal), probes.grids == 1u);
        let weight = select(1.0, light.sure, probes.local_only != 0u);
        around = mix(around, light.around * light.around, weight);
        mirrored = mix(mirrored, light.mirrored * light.mirrored, weight);
    }
    var result = hit.glow + hit.color * mix(around, mirrored, hit.metallic);
    if any(camera.sun_color > vec3f(0.0)) && dot(camera.sun, normal) > 0.0 {
        // One visibility ray. Its mask includes shadow-only casters and tests cutouts.
        let offset = max(0.0005, max(max(abs(point.x), abs(point.y)), abs(point.z)) * 0.0000005);
        if !blocked_sun(point + normal * offset, camera.sun, camera.far) {
            result += direct(hit, eye, camera.sun, camera.sun_specular) * camera.sun_color;
        }
    }
    if any(camera.fill_color > vec3f(0.0)) {
        result += direct(hit, eye, camera.fill, camera.fill_specular) * camera.fill_color;
    }
    for (var i = 0u; i < camera.lamp_count; i++) {
        let lamp = camera.lamps[i];
        let delta = lamp.position - point;
        let d2 = dot(delta, delta);
        let distance2 = d2 * lamp.inv_radius * lamp.inv_radius;
        if distance2 >= 1.0 || d2 <= 1e-8 { continue; }
        let to = delta * inverseSqrt(d2);
        let fade = 1.0 - distance2 * distance2;
        var strength = fade * fade * pow(d2, -0.5 * lamp.attenuation);
        if lamp.cone > -1.5 {
            let cosine = dot(-to, lamp.direction);
            if cosine <= lamp.cone { continue; }
            let rim = max(0.0001, (1.0 - cosine) / (1.0 - lamp.cone));
            strength *= 1.0 - pow(rim, lamp.cone_attenuation);
        }
        result += direct(hit, eye, to, lamp.specular) * lamp.color * strength;
    }
    return clamp(result, vec3f(0.0), vec3f(8192.0));
}

fn request_depth(request: vec4f) -> f32 {
    return abs(request.z) + request.w;
}

fn reflected(pixel: vec2u, size: vec2u, request: vec4f, covered: f32) -> vec4f {
    // Reject empty pixels before reconstructing a point or asking the ray scene.
    if request.z == 0.0 { return vec4f(0.0); }
    let depth = request_depth(request);
    if !(depth > 0.0 && depth <= camera.far * 1.00001) { return vec4f(0.0); }
    let z = 1.0 - abs(request.x) - abs(request.y);
    let t = max(-z, 0.0);
    let n = normalize(vec3f(request.xy - select(vec2f(-t), vec2f(t), request.xy >= vec2f(0.0)), z));
    let c = camera.clip;
    let w = c[3].w - c[2].w * depth;
    let xy = (vec2f(pixel) + 0.5) / vec2f(size) * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    let flat = (xy * w + c[2].xy * depth - c[3].xy) / vec2f(c[0].x, c[1].y);
    let view = vec3f(flat, -depth);
    let toward = select(-normalize(view), vec3f(0.0, 0.0, 1.0), c[2].w == 0.0);
    let way = normalize(mat3_from4(camera.inv_view) * reflect(-toward, n));
    // Clear the depth rounding error towards the eye before lifting along the surface normal.
    let pull = 0.000002 * depth / max(toward.z, 0.001);
    let p = (camera.inv_view * vec4f(view + pull * toward, 1.0)).xyz;
    let lift = max(0.00035, max(max(abs(p.x), abs(p.y)), abs(p.z)) * 0.0000005);
    let at = p + mat3_from4(camera.inv_view) * n * lift;
    let hit = trace(at, way, camera.far);
    let found = hit.far < camera.far && !hit.back;
    if camera.inspect != 0u {
        // Only pixels that actually called trace have colour. Green marks a
        // partial screen crossing. Blue records a miss, including a back face.
        return vec4f(vec3f(f32(found), f32(request.z < 0.0), f32(!found)) * covered, 1.0);
    }
    if !found { return vec4f(0.0); }
    return vec4f(incident(hit, at + hit.far * way, -way), 1.0);
}

@compute @workgroup_size(8, 8)
fn ray_mirror(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(answer);
    if any(id.xy >= size) { return; }
    // Every invocation, including a miss or a masked pixel, replaces the old answer.
    textureStore(answer, id.xy, reflected(id.xy, size, textureLoad(requests, id.xy, 0), 1.0));
}

// A conventional resolve can put the source halfway between two unrelated surfaces.
// Empty samples and fully satisfied screen hits do not vote. Trace once if all the
// remaining samples describe the same surface. Otherwise keep their ordinary light.
fn from_samples(pixel: vec2u, size: vec2u) -> vec4f {
    let count = textureNumSamples(request_samples);
    var covered = 0u;
    var first: vec4f;
    for (var i = 0u; i < count; i++) {
        let sample = textureLoad(request_samples, pixel, i);
        if sample.z == 0.0 { continue; }
        if covered == 0u {
            first = sample;
        } else {
            let depth = request_depth(first);
            if any(abs(first.xy - sample.xy) > vec2f(0.002)) ||
               abs(depth - request_depth(sample)) > max(0.0001, 0.00001 * depth) {
                return vec4f(0.0);
            }
            if sample.z < 0.0 { first.z = -abs(first.z); }
        }
        covered++;
    }
    return reflected(pixel, size, first, f32(covered) / f32(count));
}

@compute @workgroup_size(8, 8)
fn ray_mirror_samples(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(answer);
    if any(id.xy >= size) { return; }
    textureStore(answer, id.xy, from_samples(id.xy, size));
}
